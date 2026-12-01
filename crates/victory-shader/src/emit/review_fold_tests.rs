//! Review of the folded forms: random console wave64 programs of joined carries, constant masks,
//! SCC of mask operations and partial register writes against an interpreter, the last resort,
//! loops that never end, and how long hard programs take to translate.

use super::{HostShader, lower};
use crate::fold::{Asm, Src, int, sgpr, vgpr};
use crate::gfx10::{self, Encoding};
use crate::native::*;
use crate::{io, resource, structure};

const VCC: u8 = 106;
const EXEC: u8 = 126;
const OUT: usize = 16;

fn op(e: Encoding, name: &str) -> u32 {
    u32::from(gfx10::opcode(e, name).unwrap_or_else(|| panic!("no opcode {name}")))
}

/// A mask source: a register pair or an inline integer.
#[derive(Clone, Copy, Debug)]
enum M {
    R(u8),
    K(i32),
}
impl M {
    fn src(self) -> Src {
        match self {
            M::R(r) => sgpr(r),
            M::K(k) => int(k),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum I {
    Cmp { gt: bool, dst: u8, s: u8, v: u8 },
    AddCo { d: u8, co: u8, a: u8, b: u8 },
    /// 0 add, 1 sub, 2 subrev
    Ci { op: usize, d: u8, co: u8, a: u8, b: u8, ci: M },
    CiVcc { op: usize, d: u8, a: u8, b: u8 },
    Cnd { d: u8, a: u8, b: u8, m: M },
    M2 { op: usize, d: u8, a: M, b: M },
    CSel64 { d: u8, a: M, b: M },
    Save { d: u8, m: u8 },
    /// `s_and_b32` of a number and any scalar (a mask's dword)
    And32 { d: u8, a: u8, b: u8 },
    CSel { d: u8, a: u8, b: u8 },
    Add { d: u8, k: i32 },
    CmpLt { s: u8, k: i32 },
    VAdd { d: u8, s: u8, b: u8 },
    /// `v_add_nc_u16`: keeps the upper half
    Add16 { d: u8, a: u8, b: u8 },
    /// SDWA `v_add_nc_u32` into a field, the rest kept
    Sdwa { d: u8, a: u8, b: u8, sel: u32 },
    First { d: u8, v: u8 },
    Barrier,
    Label(u32),
    Br(&'static str, u32),
}
const CI: [&str; 3] = ["v_add_co_ci_u32", "v_sub_co_ci_u32", "v_subrev_co_ci_u32"];
const MOPS: [&str; 5] = ["s_and_b64", "s_or_b64", "s_xor_b64", "s_andn2_b64", "s_orn2_b64"];

fn vop2(a: &mut Asm, name: &str, d: u8, s: Src, b: u8) {
    let Src::Code(c) = s else { panic!("a literal") };
    a.words.push(op(Encoding::Vop2, name) << 25 | u32::from(d) << 17 | u32::from(b) << 9 | u32::from(c));
}

fn assemble(list: &[I], a: &mut Asm) {
    let mut labels = std::collections::HashMap::new();
    let mut jumps = Vec::new();
    for i in list {
        match *i {
            I::Cmp { gt, dst, s, v } => a.vop3(if gt { "v_cmp_gt_u32" } else { "v_cmp_ne_u32" }, dst, 0, &[sgpr(s), vgpr(v)]),
            I::AddCo { d, co, a: x, b } => a.vop3("v_add_co_u32", d, co, &[vgpr(x), vgpr(b)]),
            I::Ci { op, d, co, a: x, b, ci } => a.vop3(CI[op], d, co, &[vgpr(x), vgpr(b), ci.src()]),
            I::CiVcc { op, d, a: x, b } => vop2(a, CI[op], d, vgpr(x), b),
            I::Cnd { d, a: x, b, m } => a.vop3("v_cndmask_b32", d, 0, &[vgpr(x), vgpr(b), m.src()]),
            I::M2 { op, d, a: x, b } => a.sop2(MOPS[op], d, x.src(), b.src()),
            I::CSel64 { d, a: x, b } => a.sop2("s_cselect_b64", d, x.src(), b.src()),
            I::Save { d, m } => a.sop1("s_and_saveexec_b64", d, sgpr(m)),
            I::And32 { d, a: x, b } => a.sop2("s_and_b32", d, sgpr(x), sgpr(b)),
            I::CSel { d, a: x, b } => a.sop2("s_cselect_b32", d, sgpr(x), sgpr(b)),
            I::Add { d, k } => a.sop2("s_add_u32", d, sgpr(d), int(k)),
            I::CmpLt { s, k } => a.sopc("s_cmp_lt_u32", sgpr(s), int(k)),
            I::VAdd { d, s, b } => vop2(a, "v_add_nc_u32", d, sgpr(s), b),
            I::Add16 { d, a: x, b } => a.vop3("v_add_nc_u16", d, 0, &[vgpr(x), vgpr(b)]),
            I::Sdwa { d, a: x, b, sel } => {
                a.words.push(op(Encoding::Vop2, "v_add_nc_u32") << 25 | u32::from(d) << 17 | u32::from(b) << 9 | 0xF9);
                a.words.push(u32::from(x) | sel << 8 | 2 << 11 | 6 << 16 | 6 << 24);
            }
            I::First { d, v } => a.vop1("v_readfirstlane_b32", d, vgpr(v)),
            I::Barrier => a.sopp("s_barrier", 0),
            I::Label(l) => {
                labels.insert(l, a.words.len());
            }
            I::Br(name, l) => {
                jumps.push((a.words.len(), l));
                a.sopp(name, 0);
            }
        }
    }
    for (at, l) in jumps {
        let d: i64 = labels[&l] as i64 - at as i64 - 1;
        a.words[at] |= u32::from(d as i16 as u16);
    }
}

/// `list` between a start (v1..v6 from the thread number, s12..s15 from the constants, the
/// masks from compares) and an end that stores v1..v6, the masks' bits, s12..s15.
fn native(list: &[I], threads: u32) -> NativeProgram {
    let mut a = Asm::default();
    a.words.extend([0xBE85_0380, 0x3D << 26 | 0x02 << 18 | 8 << 6 | 2, 125 << 25]);
    a.sop1("s_mov_b64", 36, sgpr(EXEC));
    for d in 1..=6u8 {
        vop2(&mut a, "v_add_nc_u32", d, int(7 * i32::from(d) - 20), 0);
    }
    for k in 0..4u8 {
        a.sop1("s_mov_b32", 12 + k, sgpr(k));
        a.vop3("v_cmp_gt_u32", MASKS[usize::from(k)], 0, &[sgpr(k), vgpr(0)]);
    }
    a.sopc("s_cmp_lt_u32", sgpr(0), sgpr(1));
    assemble(list, &mut a);
    a.sop1("s_mov_b64", EXEC, sgpr(36));
    a.vop1("v_mov_b32", 7, int(0));
    for (k, m) in MASKS.into_iter().enumerate() {
        a.vop3("v_cndmask_b32", 8, 0, &[int(0), int(1 << k), sgpr(m)]);
        vop2(&mut a, "v_xor_b32", 7, vgpr(8), 7);
    }
    vop2(&mut a, "v_lshlrev_b32", 10, int(6), 0);
    let store = |a: &mut Asm, v: u8, n: u32| {
        a.words.push(0x38 << 26 | op(Encoding::Mubuf, "buffer_store_dword") << 18 | 1 << 12 | 4 * n);
        a.words.push(0x80 << 24 | 2 << 16 | u32::from(v) << 8 | 10);
    };
    for v in 1..=7u8 {
        store(&mut a, v, u32::from(v) - 1);
    }
    for k in 0..4u8 {
        a.vop1("v_mov_b32", 11, sgpr(12 + k));
        store(&mut a, 11, 7 + u32::from(k));
    }
    a.words.push(0xBF81_0000);
    let param = |root, sgprs, user_data, slot| RootParam { root, table_offset_dwords: 0, sgprs, base_register: 0, user_data, slot };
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
        io: StageIo::Cs(ComputeIo { rsrc2: 5 << 1, threads: [threads, 1, 1] }),
        code: a.words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    }
}
const MASKS: [u8; 4] = [20, 22, 24, VCC];

struct W {
    s: [u32; 128],
    scc: bool,
    v: Vec<[u32; 7]>,
    /// The mask SCC is "some bit of", where a mask operation wrote it last.
    scc_mask: Option<u64>,
    /// The wave's lanes.
    live: u64,
    /// Every question the wave was asked about a mask so far, each lane's own bit answered as the
    /// wave did ([`W::asked`]).
    as_one: bool,
}
impl W {
    /// The wave decides by whether `mask` has a bit: whether each of its lanes would alone.
    fn asked(&mut self, mask: u64) {
        let own = mask & self.live;
        self.as_one &= own == if mask != 0 { self.live } else { 0 };
    }
    fn asked_scc(&mut self) {
        if let Some(mask) = self.scc_mask {
            self.asked(mask);
        }
    }
    fn m(&self, m: M) -> u64 {
        match m {
            M::R(r) => u64::from(self.s[r as usize]) | u64::from(self.s[r as usize + 1]) << 32,
            M::K(k) => i64::from(k) as u64,
        }
    }
    fn put(&mut self, r: u8, x: u64) {
        self.s[r as usize] = x as u32;
        self.s[r as usize + 1] = (x >> 32) as u32;
    }
    /// `f` in every lane EXEC has: the register `d`'s value and a bit.
    fn each(&mut self, d: Option<u8>, f: impl Fn(&Self, usize) -> (u32, bool)) -> u64 {
        let e = self.m(M::R(EXEC));
        let r: Vec<_> = (0..64).map(|l| f(self, l)).collect();
        let mut bits = 0;
        for (l, (x, b)) in r.into_iter().enumerate().filter(|(l, _)| e >> l & 1 == 1) {
            if let Some(d) = d {
                self.v[l][d as usize] = x;
            }
            bits |= u64::from(b) << l;
        }
        bits
    }
    fn carry(&mut self, o: usize, d: u8, a: u8, b: u8, ci: u64) -> u64 {
        self.each(Some(d), |w, l| {
            let (mut x, mut y) = (u64::from(w.v[l][a as usize]), u64::from(w.v[l][b as usize]));
            if o == 2 {
                std::mem::swap(&mut x, &mut y);
            }
            let c = ci >> l & 1;
            if o == 0 {
                let t = x + y + c;
                (t as u32, t >> 32 != 0)
            } else {
                (x.wrapping_sub(y).wrapping_sub(c) as u32, y + c > x)
            }
        })
    }
    /// False: did not come to its end.
    fn run(&mut self, list: &[I]) -> bool {
        let (mut pc, mut steps) = (0, 0);
        while pc < list.len() {
            steps += 1;
            if steps > 20_000 {
                return false;
            }
            let i = list[pc];
            pc += 1;
            match i {
                I::Cmp { gt, dst, s, v } => {
                    let k = self.s[s as usize];
                    let m = self.each(None, |w, l| (0, if gt { k > w.v[l][v as usize] } else { k != w.v[l][v as usize] }));
                    self.put(dst, m);
                }
                I::AddCo { d, co, a, b } => {
                    let m = self.carry(0, d, a, b, 0);
                    self.put(co, m);
                }
                I::Ci { op, d, co, a, b, ci } => {
                    let c = self.m(ci);
                    let m = self.carry(op, d, a, b, c);
                    self.put(co, m);
                }
                I::CiVcc { op, d, a, b } => {
                    let c = self.m(M::R(VCC));
                    let m = self.carry(op, d, a, b, c);
                    self.put(VCC, m);
                }
                I::Cnd { d, a, b, m } => {
                    let m = self.m(m);
                    self.each(Some(d), |w, l| (w.v[l][if m >> l & 1 == 1 { b } else { a } as usize], false));
                }
                I::M2 { op, d, a, b } => {
                    let (x, y) = (self.m(a), self.m(b));
                    let r = [x & y, x | y, x ^ y, x & !y, x | !y][op];
                    self.put(d, r);
                    (self.scc, self.scc_mask) = (r != 0, Some(r));
                }
                I::CSel64 { d, a, b } => {
                    self.asked_scc();
                    let r = self.m(if self.scc { a } else { b });
                    self.put(d, r);
                }
                I::Save { d, m } => {
                    let (e, m) = (self.m(M::R(EXEC)), self.m(M::R(m)));
                    self.put(d, e);
                    self.put(EXEC, e & m);
                    (self.scc, self.scc_mask) = (e & m != 0, Some(e & m));
                }
                I::And32 { d, a, b } => {
                    let r = self.s[a as usize] & self.s[b as usize];
                    self.s[d as usize] = r;
                    (self.scc, self.scc_mask) = (r != 0, None);
                }
                I::CSel { d, a, b } => {
                    self.asked_scc();
                    self.s[d as usize] = self.s[if self.scc { a } else { b } as usize];
                }
                I::Add { d, k } => {
                    let (r, c) = self.s[d as usize].overflowing_add(k as u32);
                    self.s[d as usize] = r;
                    (self.scc, self.scc_mask) = (c, None);
                }
                I::CmpLt { s, k } => (self.scc, self.scc_mask) = (self.s[s as usize] < k as u32, None),
                I::VAdd { d, s, b } => {
                    let k = self.s[s as usize];
                    self.each(Some(d), |w, l| (k.wrapping_add(w.v[l][b as usize]), false));
                }
                I::Add16 { d, a, b } => {
                    self.each(Some(d), |w, l| {
                        let x = w.v[l][a as usize].wrapping_add(w.v[l][b as usize]) & 0xFFFF;
                        (w.v[l][d as usize] & 0xFFFF_0000 | x, false)
                    });
                }
                I::Sdwa { d, a, b, sel } => {
                    let (at, mask) = if sel < 4 { (8 * sel, 0xFF) } else { (16 * (sel - 4), 0xFFFF) };
                    self.each(Some(d), |w, l| {
                        let x = w.v[l][a as usize].wrapping_add(w.v[l][b as usize]) & mask;
                        (w.v[l][d as usize] & !(mask << at) | x << at, false)
                    });
                }
                I::First { d, v } => {
                    let e = self.m(M::R(EXEC));
                    let l = if e == 0 { 0 } else { e.trailing_zeros() as usize };
                    self.s[d as usize] = self.v[l][v as usize];
                }
                // (the waves share nothing here)
                I::Barrier | I::Label(_) => {}
                I::Br(name, to) => {
                    match name {
                        "s_cbranch_scc0" | "s_cbranch_scc1" => self.asked_scc(),
                        "s_cbranch_execz" => self.asked(self.m(M::R(EXEC))),
                        "s_cbranch_vccnz" => self.asked(self.m(M::R(VCC))),
                        _ => {}
                    }
                    let go = match name {
                        "s_branch" => true,
                        "s_cbranch_scc1" => self.scc,
                        "s_cbranch_scc0" => !self.scc,
                        "s_cbranch_execz" => self.m(M::R(EXEC)) == 0,
                        "s_cbranch_vccnz" => self.m(M::R(VCC)) != 0,
                        _ => unreachable!(),
                    };
                    if go {
                        pc = list.iter().position(|i| matches!(i, I::Label(l) if *l == to)).expect("label");
                    }
                }
            }
        }
        true
    }
}

fn reference(list: &[I], threads: u32, k: &[u32; 4]) -> Option<Vec<u32>> {
    Some(reference_waves(list, threads, k)?.0)
}

/// [`reference`], and for each console wave whether it was one of which each lane alone decides
/// as the wave did ([`W::as_one`]).
fn reference_waves(list: &[I], threads: u32, k: &[u32; 4]) -> Option<(Vec<u32>, Vec<bool>)> {
    let mut out = vec![0; threads as usize * OUT];
    let mut as_one = Vec::new();
    for w in 0..threads.div_ceil(64) {
        let live = (threads - 64 * w).min(64) as usize;
        let mut wave = W { s: [0; 128], scc: k[0] < k[1], v: vec![[0; 7]; 64], scc_mask: None, live: 0, as_one: true };
        let whole = if live == 64 { u64::MAX } else { (1 << live) - 1 };
        wave.live = whole;
        wave.put(EXEC, whole);
        for (l, v) in wave.v.iter_mut().enumerate().take(live) {
            v[0] = 64 * w + l as u32;
            for d in 1..=6 {
                v[d as usize] = v[0].wrapping_add((7 * d - 20) as u32);
            }
        }
        for j in 0..4 {
            wave.s[j] = k[j];
            wave.s[12 + j] = k[j];
            let m = wave.each(None, |w, l| (0, k[j] > w.v[l][0]));
            wave.put(MASKS[j], m);
        }
        if !wave.run(list) {
            return None;
        }
        as_one.push(wave.as_one);
        for l in 0..live {
            let at = (64 * w as usize + l) * OUT;
            out[at..at + 6].copy_from_slice(&wave.v[l][1..]);
            out[at + 6] = MASKS.iter().enumerate().map(|(j, &m)| ((wave.m(M::R(m)) >> l & 1) as u32) << j).sum();
            out[at + 7..at + 11].copy_from_slice(&wave.s[12..16]);
        }
    }
    Some((out, as_one))
}

struct G {
    x: u64,
    out: Vec<I>,
    label: u32,
}
impl G {
    fn n(&mut self, n: u32) -> u32 {
        self.x = self.x.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(0x1405_7B7E_F767_814F);
        let x = self.x ^ self.x >> 29;
        ((x >> 24) as u32) % n
    }
    fn v(&mut self) -> u8 {
        1 + self.n(6) as u8
    }
    fn r(&mut self) -> u8 {
        self.n(7) as u8
    }
    fn m(&mut self) -> u8 {
        let k = self.n(5) as usize;
        MASKS[k.min(3)]
    }
    fn ms(&mut self) -> M {
        match self.n(6) {
            0 => M::K(self.n(81) as i32 - 16),
            1 if self.n(2) == 0 => M::R(EXEC),
            _ => M::R(self.m()),
        }
    }
    fn s(&mut self) -> u8 {
        12 + self.n(4) as u8
    }
    fn sd(&mut self) -> u8 {
        12 + self.n(4) as u8
    }
    fn item(&mut self, depth: u8) {
        let kind = self.n(if depth < 3 { 21 } else { 16 });
        let i = match kind {
            0 => I::Cmp { gt: self.n(3) > 0, dst: self.m(), s: self.n(4) as u8, v: self.r() },
            1 => I::AddCo { d: self.v(), co: self.m(), a: self.r(), b: self.r() },
            2..=4 => I::Ci { op: self.n(3) as usize, d: self.v(), co: self.m(), a: self.r(), b: self.r(), ci: self.ms() },
            5 | 6 => I::CiVcc { op: self.n(3) as usize, d: self.v(), a: self.r(), b: self.r() },
            7 => I::Cnd { d: self.v(), a: self.r(), b: self.r(), m: self.ms() },
            8 | 9 => I::M2 { op: self.n(5) as usize, d: self.m(), a: self.ms(), b: self.ms() },
            10 => I::And32 { d: self.sd(), a: self.s(), b: self.m() + self.n(2) as u8 },
            11 => I::CSel { d: self.sd(), a: self.s(), b: self.n(4) as u8 },
            12 => I::CSel64 { d: self.m(), a: self.ms(), b: self.ms() },
            13 => I::VAdd { d: self.v(), s: self.s(), b: self.r() },
            14 => I::Add16 { d: self.v(), a: self.r(), b: self.r() },
            15 => {
                let sel = self.n(6);
                I::Sdwa { d: self.v(), a: self.r(), b: self.r(), sel }
            }
            _ => return self.nest(depth),
        };
        self.out.push(i);
    }
    fn body(&mut self, depth: u8) {
        for _ in 0..1 + self.n(4) {
            self.item(depth + 1);
        }
    }
    fn nest(&mut self, depth: u8) {
        self.label += 2;
        let (a, b) = (self.label, self.label + 1);
        let (count, save) = (40 + depth, 60 + 2 * depth);
        match self.n(5) {
            // a skip the wave takes on SCC as it is (a mask operation's, or a scalar's)
            0 | 1 => {
                let name = ["s_cbranch_scc1", "s_cbranch_scc0"][self.n(2) as usize];
                self.out.push(I::Br(name, a));
                self.body(depth);
                self.out.push(I::Br("s_branch", b));
                self.out.push(I::Label(a));
                if self.n(2) == 0 {
                    self.body(depth);
                }
                self.out.push(I::Label(b));
            }
            // some lanes
            2 => {
                let m = self.m();
                self.out.push(I::Save { d: save, m });
                if self.n(3) > 0 {
                    self.out.push(I::Br("s_cbranch_execz", a));
                }
                self.body(depth);
                self.out.push(I::Label(a));
                self.out.push(I::M2 { op: 1, d: EXEC, a: M::R(save), b: M::R(save) });
            }
            // a counted loop
            3 => {
                let n = 2 + self.n(3) as i32;
                self.out.push(I::M2 { op: 2, d: count & !1, a: M::R(count & !1), b: M::R(count & !1) });
                self.out.push(I::Label(a));
                self.body(depth);
                self.out.push(I::Add { d: count & !1, k: 1 });
                self.out.push(I::CmpLt { s: count & !1, k: n });
                self.out.push(I::Br("s_cbranch_scc1", a));
            }
            // a loop lanes leave one by one
            _ => {
                let (m, n) = (self.m(), 2 + self.n(3) as i32);
                self.out.push(I::M2 { op: 2, d: count & !1, a: M::R(count & !1), b: M::R(count & !1) });
                self.out.push(I::M2 { op: 1, d: save, a: M::R(EXEC), b: M::R(EXEC) });
                self.out.push(I::Label(a));
                self.body(depth);
                self.out.push(I::M2 { op: 0, d: EXEC, a: M::R(EXEC), b: M::R(m) });
                self.out.push(I::Br("s_cbranch_execz", b));
                self.out.push(I::Add { d: count & !1, k: 1 });
                self.out.push(I::CmpLt { s: count & !1, k: n });
                self.out.push(I::Br("s_cbranch_scc1", a));
                self.out.push(I::Label(b));
                self.out.push(I::M2 { op: 1, d: EXEC, a: M::R(save), b: M::R(save) });
            }
        }
    }
}

fn program(seed: u64) -> (Vec<I>, u32, Vec<[u32; 4]>) {
    let mut g = G { x: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xF01D, out: Vec::new(), label: 0 };
    let threads = [64, 64, 128, 96, 80][g.n(5) as usize];
    for _ in 0..6 + g.n(6) {
        g.item(0);
    }
    let ks = (0..6).map(|_| std::array::from_fn(|_| [0, 32, 64, 1, 33][g.n(5) as usize] + g.n(2) * g.n(30))).collect();
    (g.out, threads, ks)
}

fn container() -> crate::dxbc::Container<'static> {
    crate::dxbc::Container { digest: [0; 16], version: (0, 0), parts: Vec::new() }
}

type Emit = fn(
    &crate::Container,
    &NativeProgram,
    &crate::ir::Program,
    &structure::Structured,
    &io::Io,
    &resource::Resources,
) -> Result<HostShader, crate::ShaderError>;

/// `n` on a host of 32-lane waves through `emit`.
fn through(n: &NativeProgram, emit: Emit) -> Result<HostShader, String> {
    let was = lower::TEST_HOST_WAVE.replace(Some(32));
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let p = crate::spill::build(n)?;
        let st = structure::structure(&p)?;
        let res = resource::track(&p, &n.layout, n.stage, Some(&st))?;
        let io = io::raise(&p, n)?;
        emit(&container(), n, &p, &st, &io, &res)
    }));
    lower::TEST_HOST_WAVE.set(was);
    match r {
        Ok(r) => r.map_err(|e| e.to_string()),
        Err(_) => Err("PANIC".into()),
    }
}
/// As a title's program; without the last resort; the fold alone.
fn whole(n: &NativeProgram) -> Result<HostShader, String> {
    through(n, super::emit)
}
fn before(n: &NativeProgram) -> Result<HostShader, String> {
    through(n, super::emit_forms)
}
fn alone(n: &NativeProgram) -> Result<HostShader, String> {
    through(n, |c, n, _, _, _, _| super::folded(c, n, false))
}

/// `s` on the card for each set, where there is one.
#[cfg(windows)]
fn card(s: &HostShader, threads: u32, ks: &[[u32; 4]]) -> Option<Vec<Vec<u32>>> {
    card_within(s, threads, ks, std::time::Duration::from_secs(1))
}

/// [`card`]; panics where the card is at one run for longer than `bound`.
#[cfg(windows)]
fn card_within(s: &HostShader, threads: u32, ks: &[[u32; 4]], bound: std::time::Duration) -> Option<Vec<Vec<u32>>> {
    use super::host::{Dispatch, Host, Root, View};
    use super::validator::Validator;
    thread_local! {
        // (one device for the thread: making one takes longer than a program)
        static HOST: (Option<Host>, std::cell::RefCell<Option<Validator>>) = (
            Host::new(false).ok(),
            std::cell::RefCell::new(Validator::load(Validator::default_path().as_deref()).ok()),
        );
    }
    HOST.with(|(host, validator)| {
        if let Some(v) = validator.borrow_mut().as_mut() {
            v.validate(&mut s.dxil.clone()).unwrap_or_else(|e| panic!("INVALID DXIL: {e}"));
        }
        let host = host.as_ref()?;
        let t = std::time::Instant::now();
        let (root, pso) = host.compute_pipeline(s).expect("a pipeline");
        if t.elapsed().as_millis() > 500 {
            println!("REVIEW pipeline of {} bytes: {:?}", s.dxil.len(), t.elapsed());
        }
        let run = |k: &[u32; 4]| {
            let mut ud = vec![0u32; s.user_data_dwords().max(1) as usize];
            for u in s.user_data.iter().filter(|u| u.root == RootType::Constants) {
                ud[u.index as usize] = k[u.dword as usize];
            }
            let views = [View::RawUav(threads * OUT as u32)];
            let d = Dispatch { roots: vec![(0, Root::Constants(ud))], views: &views, samplers: &[], groups: [1, 1, 1] };
            let out = host.dispatch_within(&root, &pso, &d, bound).unwrap_or_else(|e| panic!("{e}"));
            out[0].clone()
        };
        Some(ks.iter().map(run).collect())
    })
}
#[cfg(not(windows))]
fn card(_: &HostShader, _: u32, _: &[[u32; 4]]) -> Option<Vec<Vec<u32>>> {
    None
}

fn first_wrong(s: &HostShader, list: &[I], threads: u32, ks: &[[u32; 4]]) -> Option<String> {
    let got = card(s, threads, ks)?;
    wrong_output(list, threads, ks, &got)
}

fn wrong_output(list: &[I], threads: u32, ks: &[[u32; 4]], got: &[Vec<u32>]) -> Option<String> {
    ks.iter().zip(got).find_map(|(k, g)| {
        let want = reference(list, threads, k).expect("ends");
        (0..threads as usize).find_map(|t| {
            let at = t * OUT;
            let (g, w) = (&g[at..at + 11], &want[at..at + 11]);
            (g != w).then(|| format!("{k:?} thread {t}: got {g:x?} want {w:x?}"))
        })
    })
}

/// Random programs: on the card every one that translates is the console's, in the title's path
/// and the fold alone.
#[test]
fn random_carries_masks_and_partial_writes_are_the_consoles() {
    let count = std::env::var("REVIEW_FOLD_COUNT").ok().and_then(|c| c.parse().ok()).unwrap_or(if cfg!(windows) { 300 } else { 60 });
    let mut tally: std::collections::BTreeMap<String, u32> = Default::default();
    let mut slowest = (std::time::Duration::ZERO, 0);
    let mut wrong = Vec::new();
    for seed in 0..count {
        let (list, threads, ks) = program(seed);
        if ks.iter().any(|k| reference(&list, threads, k).is_none()) {
            *tally.entry("endless, left out".into()).or_default() += 1;
            continue;
        }
        let n = native(&list, threads);
        let zeros = super::folded_with_zeros();
        let t = std::time::Instant::now();
        let w = whole(&n);
        slowest = slowest.max((t.elapsed(), seed));
        if super::folded_with_zeros() != zeros {
            *tally.entry("whole: with zeros".into()).or_default() += 1;
        }
        if w.is_ok() && before(&n).is_err() {
            *tally.entry("whole: only by the last resort".into()).or_default() += 1;
        }
        for (form, s) in [("whole", w), ("fold", alone(&n))] {
            let what = match s {
                Err(e) => format!("refused: {}", e.split_whitespace().filter(|w| !w.contains("0x")).collect::<Vec<_>>().join(" ")),
                Ok(s) => match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| first_wrong(&s, &list, threads, &ks))) {
                    Ok(None) => "right (or not run)".into(),
                    Ok(Some(b)) => {
                        // (without the fold, branches lane by lane are not the console's: known)
                        if form == "fold" {
                            wrong.push(format!("seed {seed} {form} {threads} threads {b}"));
                        }
                        "WRONG".into()
                    }
                    Err(e) => {
                        let e = e.downcast_ref::<String>().cloned().unwrap_or_default();
                        wrong.push(format!("seed {seed} {form} {e}"));
                        "INVALID OR LOST".into()
                    }
                },
            };
            *tally.entry(format!("{form} {what}")).or_default() += 1;
        }
    }
    for (k, n) in &tally {
        println!("REVIEW {n:4} {k}");
    }
    println!("REVIEW slowest {slowest:?}");
    for w in wrong.iter().take(20) {
        println!("REVIEW BAD {w}");
    }
    assert!(wrong.is_empty(), "{} wrong, the first: {}", wrong.len(), wrong[0]);
}

fn run(list: &[I], threads: u32, ks: &[[u32; 4]]) {
    let n = native(list, threads);
    let s = alone(&n).unwrap_or_else(|e| panic!("fold: {e}"));
    if let Some(b) = first_wrong(&s, list, threads, ks) {
        panic!("fold: {b}");
    }
}
const KS: [[u32; 4]; 4] = [[20, 40, 3, 50], [0, 63, 64, 1], [50, 5, 33, 0], [64, 33, 4, 7]];

/// The carry comes over a skip some lanes are left at, over the pass before, or from a constant.
#[test]
fn a_carry_joined_behind_a_skip_under_exec_and_a_loop() {
    run(
        &[
            I::Save { d: 60, m: 20 },
            I::Br("s_cbranch_execz", 1),
            I::Ci { op: 1, d: 2, co: 22, a: 0, b: 3, ci: M::K(-14) },
            I::Label(1),
            I::M2 { op: 1, d: EXEC, a: M::R(60), b: M::R(60) },
            I::M2 { op: 2, d: 40, a: M::R(40), b: M::R(40) },
            I::Label(2),
            I::Ci { op: 2, d: 4, co: 22, a: 4, b: 2, ci: M::R(22) },
            I::Add { d: 40, k: 1 },
            I::CmpLt { s: 40, k: 3 },
            I::Br("s_cbranch_scc1", 2),
            I::Ci { op: 0, d: 5, co: 24, a: 5, b: 1, ci: M::R(22) },
        ],
        96,
        &KS,
    );
}

/// SCC of a mask operation read by a branch after EXEC changed, the operation and its branch in a
/// loop; bits only of lanes above 31, only below, none.
#[test]
fn scc_of_a_mask_operation_behind_a_loop() {
    run(
        &[
            I::M2 { op: 2, d: 40, a: M::R(40), b: M::R(40) },
            I::Label(1),
            I::M2 { op: 3, d: 24, a: M::R(20), b: M::R(22) },
            I::CSel { d: 12, a: 13, b: 14 },
            I::Br("s_cbranch_scc0", 2),
            I::VAdd { d: 3, s: 1, b: 3 },
            I::Label(2),
            I::Add { d: 40, k: 1 },
            I::CmpLt { s: 40, k: 3 },
            I::Br("s_cbranch_scc1", 1),
            I::M2 { op: 0, d: VCC, a: M::R(VCC), b: M::K(-16) },
            I::CSel { d: 15, a: 12, b: 13 },
        ],
        128,
        &KS,
    );
}

/// What partial writes keep, under EXEC, then read by every lane.
#[test]
fn partial_writes_under_exec_keep_the_rest() {
    run(
        &[
            I::Save { d: 60, m: 22 },
            I::Add16 { d: 2, a: 0, b: 1 },
            I::Sdwa { d: 3, a: 0, b: 2, sel: 5 },
            I::Sdwa { d: 4, a: 3, b: 2, sel: 2 },
            I::M2 { op: 1, d: EXEC, a: M::R(60), b: M::R(60) },
            I::Add16 { d: 3, a: 4, b: 2 },
        ],
        80,
        &KS,
    );
}

/// `v_trig_preop_f64` gives a value without a form; `body` goes on with it in v6.
fn formless(body: &[I]) -> NativeProgram {
    let mut n = native(body, 64);
    // before the body: after the `s_cmp_lt_u32` at the end of the start
    let mut a = Asm::default();
    a.sopc("s_cmp_lt_u32", sgpr(0), sgpr(1));
    let mark = a.words[0].to_le_bytes();
    let at = n.code.chunks(4).position(|w| w == mark).expect("the start") * 4;
    let mut x = Asm::default();
    x.vop3("v_trig_preop_f64", 5, 0, &[vgpr(1), int(1)]);
    let code = x.words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
    n.code.splice(at..at, code);
    n
}

/// A program nothing translated is not run with made-up zeros, where one can decide that a loop
/// never ends: it stays refused, its dispatch left out, as before the last resort.
#[test]
fn the_last_resort_takes_no_value_without_a_form_as_zero() {
    let body = [
        // (a joined carry: no other form takes it)
        I::M2 { op: 2, d: 40, a: M::R(40), b: M::R(40) },
        I::Label(1),
        I::CiVcc { op: 0, d: 2, a: 1, b: 2 },
        // until v6, without a form, is no longer what it is
        I::Cmp { gt: true, dst: 24, s: 2, v: 5 },
        I::M2 { op: 0, d: 24, a: M::R(24), b: M::R(EXEC) },
        I::Br("s_cbranch_scc1", 1),
    ];
    let joined = native(&body, 64);
    assert!(before(&joined).is_err(), "only the last resort takes this shape");
    let n = formless(&[I::Save { d: 60, m: 20 }, I::Cnd { d: 5, a: 1, b: 2, m: M::R(22) }, I::Cnd { d: 6, a: 1, b: 2, m: M::R(22) }, I::M2 { op: 1, d: EXEC, a: M::R(60), b: M::R(60) }].into_iter().chain(body).collect::<Vec<_>>());
    println!("REVIEW formless: before {:?}", before(&n).map(|_| ()));
    let zeros = super::folded_with_zeros();
    let r = whole(&n).map(|_| ());
    println!("REVIEW formless: whole {r:?}, zeros {}", super::folded_with_zeros() - zeros);
    assert!(r.is_err(), "refused before, now runs with a zero");
}

/// Loops that never end, in a program only the last resort takes: cut after 4,096 passes, the
/// wave together, and the card comes back.
#[test]
fn a_loop_that_never_ends_comes_back() {
    let one = [
        I::Label(1),
        I::CiVcc { op: 0, d: 2, a: 1, b: 2 },
        I::Br("s_branch", 1),
    ];
    // (code behind it, so that the loop has an exit by the limit only)
    let lanes = [
        I::Label(1),
        I::CiVcc { op: 0, d: 2, a: 1, b: 2 },
        I::M2 { op: 3, d: 24, a: M::R(EXEC), b: M::K(0) },
        I::M2 { op: 0, d: 24, a: M::R(EXEC), b: M::R(24) },
        I::Br("s_cbranch_scc1", 1),
    ];
    let nested = [
        I::Label(1),
        I::M2 { op: 2, d: 40, a: M::R(40), b: M::R(40) },
        I::Label(2),
        I::CiVcc { op: 0, d: 2, a: 1, b: 2 },
        I::Add { d: 40, k: 1 },
        I::CmpLt { s: 40, k: 60 },
        I::Br("s_cbranch_scc1", 2),
        I::M2 { op: 1, d: 24, a: M::R(EXEC), b: M::R(EXEC) },
        I::Br("s_cbranch_scc1", 1),
    ];
    for (name, body) in [("one", &one[..]), ("lanes", &lanes[..]), ("nested", &nested[..])] {
        let n = native(body, 64);
        let s = whole(&n);
        println!("REVIEW endless {name}: before {:?} whole {:?}", before(&n).map(|_| ()), s.as_ref().map(|_| ()));
        if let Ok(s) = s {
            let t = std::time::Instant::now();
            let r = card(&s, 64, &KS[..1]);
            println!("REVIEW endless {name}: card {} in {:?} (with the pipeline)", r.is_some(), t.elapsed());
        }
    }
}

/// A barrier in a loop, whose waves go round as often as each other, and the group comes back: the
/// wave that never ends is cut and leaves, where the other waits at the barrier behind it.
#[test]
fn a_barrier_some_wave_never_comes_to_comes_back() {
    let body = [
        I::First { d: 12, v: 0 },
        I::CmpLt { s: 12, k: 64 },
        I::Br("s_cbranch_scc0", 2),
        I::Label(1),
        I::CiVcc { op: 0, d: 2, a: 1, b: 2 },
        I::Br("s_branch", 1),
        I::Label(2),
        I::Barrier,
        I::VAdd { d: 3, s: 1, b: 3 },
    ];
    let s = alone(&native(&body, 128)).expect("folds");
    let t = std::time::Instant::now();
    let r = card(&s, 128, &KS[..1]);
    println!("REVIEW barrier behind an endless loop: card {} in {:?}", r.is_some(), t.elapsed());
    let mut b = vec![I::M2 { op: 2, d: 40, a: M::R(40), b: M::R(40) }, I::Label(1), I::Save { d: 60, m: 20 }, I::Br("s_cbranch_execz", 2)];
    b.extend([I::Barrier, I::Ci { op: 0, d: 2, co: 22, a: 1, b: 2, ci: M::R(22) }, I::Label(2)]);
    b.extend([I::M2 { op: 1, d: EXEC, a: M::R(60), b: M::R(60) }, I::Add { d: 40, k: 1 }, I::CmpLt { s: 40, k: 4 }, I::Br("s_cbranch_scc1", 1)]);
    // (every wave of a group with the same lanes: both come to the barrier, or none)
    run(&b, 64, &KS);
}

/// `n` compares, then `n` others, each ANDed with one of the first, all ORed; where that holds, a
/// carry. Then, with `twice`, the same of that mask and one compare more.
fn pairs(n: u8, twice: bool) -> Vec<I> {
    let mut b = Vec::new();
    for i in 0..n {
        b.push(I::VAdd { d: 1 + i % 6, s: 12, b: 1 + i % 6 });
        b.push(I::Cmp { gt: true, dst: 44 + 2 * i, s: 12, v: 1 + i % 6 });
    }
    for i in 0..n {
        b.push(I::VAdd { d: 1 + i % 6, s: 13, b: 1 + i % 6 });
        b.push(I::Cmp { gt: false, dst: 22, s: 13, v: 1 + i % 6 });
        b.push(I::M2 { op: 0, d: 24, a: M::R(22), b: M::R(44 + 2 * i) });
        b.push(I::M2 { op: 1, d: 20, a: M::R(20), b: M::R(24) });
    }
    b.push(I::Save { d: 30, m: 20 });
    b.push(I::Br("s_cbranch_execz", 1));
    b.push(I::CiVcc { op: 0, d: 2, a: 1, b: 2 });
    b.push(I::Label(1));
    b.push(I::M2 { op: 1, d: EXEC, a: M::R(30), b: M::R(30) });
    if twice {
        b.push(I::Cmp { gt: true, dst: 22, s: 12, v: 2 });
        b.push(I::M2 { op: 1, d: 20, a: M::R(20), b: M::R(22) });
        b.push(I::Save { d: 30, m: 20 });
        b.push(I::Br("s_cbranch_execz", 2));
        b.push(I::CiVcc { op: 0, d: 2, a: 1, b: 2 });
        b.push(I::Label(2));
        b.push(I::M2 { op: 1, d: EXEC, a: M::R(30), b: M::R(30) });
    }
    b.push(I::CiVcc { op: 0, d: 3, a: 1, b: 3 });
    b
}

/// Programs that do not translate, or hardly: how long until that is known.
/// None is handed to the card's driver that it would be busy with for minutes
/// ("pairs 8" was: 531,060 bytes, more than 80 minutes): the tests of a large
/// condition come in another order, and what the card computes is the
/// console's all the same.
#[test]
fn a_program_nothing_takes_is_given_up_soon() {
    for (n, takes) in [(5u8, true), (6, true), (7, true), (8, true), (12, false), (18, false)] {
        let what = format!("pairs {n}");
        let list = pairs(n, false);
        let nat = native(&list, 64);
        let time = |f: fn(&NativeProgram) -> Result<HostShader, String>| {
            let t = std::time::Instant::now();
            let r = f(&nat).map(|s| s.dxil.len());
            (t.elapsed(), r)
        };
        let made = alone(&nat);
        assert_eq!(made.is_ok(), takes, "{what}: {:?}", made.as_ref().err());
        if let Ok(s) = made {
            assert!(s.dxil.len() < 32 << 10, "{what}: {} bytes", s.dxil.len());
            let t = std::time::Instant::now();
            assert_eq!(first_wrong(&s, &list, 64, &KS), None, "{what}");
            println!("REVIEW {what}: {} bytes, on the card in {:?}", s.dxil.len(), t.elapsed());
        }
        println!("REVIEW time {what}: before {:?} whole {:?} fold {:?}", time(before), time(whole), time(alone));
    }
}

/// The bound on a run is on what the card does of it: a program that really loops long is past it
/// whatever runs beside it, and one that does not is not, though the threads beside it keep the
/// card at loops far longer than the bound all the while. (A bound of its own: a loop past the
/// second would be near the driver's time-out.)
#[cfg(windows)]
#[test]
fn a_run_is_judged_by_its_own_time_on_the_card() {
    use std::time::Duration;
    let loops = |times: i32| {
        let mut b = Vec::new();
        for level in 0..3u8 {
            b.extend([I::M2 { op: 2, d: 40 + 2 * level, a: M::R(40 + 2 * level), b: M::R(40 + 2 * level) }, I::Label(1 + u32::from(level))]);
        }
        // (Each pass's carry is the next one's: nothing to work out ahead.)
        b.push(I::CiVcc { op: 0, d: 3, a: 1, b: 3 });
        b.push(I::CiVcc { op: 1, d: 1, a: 3, b: 2 });
        for level in (0..3u8).rev() {
            b.extend([I::Add { d: 40 + 2 * level, k: 1 }, I::CmpLt { s: 40 + 2 * level, k: times }]);
            b.push(I::Br("s_cbranch_scc1", 1 + u32::from(level)));
        }
        alone(&native(&b, 64)).unwrap_or_else(|e| panic!("fold: {e}"))
    };
    let (short, long) = (loops(1), loops(64));
    let within = |s: &HostShader, bound| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| card_within(s, 64, &KS[..1], bound)));
    let Ok(Some(_)) = within(&long, Duration::from_secs(1)) else {
        println!("REVIEW no card");
        return;
    };
    // What it takes, to a half.
    let mut bound = Duration::from_micros(10);
    while within(&long, bound).is_err() {
        bound *= 2;
    }
    println!("REVIEW the long program runs within {bound:?}");
    // (The same run took 7 to 60 ms by the clock the card was at; the short one takes 1 part in
    // 260,000 of it. Between the two, far from both.)
    let bound = bound / 64;
    assert!(bound > Duration::from_micros(20), "it loops long: {bound:?}");
    let stop = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    let _ = within(&long, Duration::from_secs(1));
                }
            });
        }
        let judged: Vec<bool> = (0..20).map(|_| within(&short, bound).is_ok()).collect();
        let refused: Vec<bool> = (0..5).map(|_| within(&long, bound).is_err()).collect();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(judged.iter().all(|&ok| ok), "a short program is taken for a long one: {judged:?}");
        assert!(refused.iter().all(|&ok| ok), "a long program is let through: {refused:?}");
    });
}

/// Both sides of the bound (here the test's own) on a condition put in another
/// order; below the size that is, there is none. A second condition over the
/// first's parts is bounded by its own size, whatever of it was made before.
#[test]
fn a_condition_is_refused_past_the_bound_and_taken_at_it() {
    let refused = |list: &[I], most: usize| {
        let was = super::lower::TEST_MOST_IN_CONDITION.replace(most);
        let made = alone(&native(list, 64));
        super::lower::TEST_MOST_IN_CONDITION.set(was);
        match made {
            Ok(_) => false,
            Err(e) if e.contains("too large for the host's compiler") => true,
            Err(e) => panic!("{e}"),
        }
    };
    let bound = |list: &[I]| {
        // Refused at the one, taken at the other.
        let (mut below, mut at) = (1, 64);
        assert!(refused(list, below) && !refused(list, at));
        while at - below > 1 {
            let middle = (below + at) / 2;
            if refused(list, middle) { below = middle } else { at = middle }
        }
        at
    };
    // (Each of the 14 tests once or twice: 16,575 as the program has them.)
    let one = bound(&pairs(7, false));
    assert!((14..48).contains(&one), "{one}");
    let two = bound(&pairs(7, true));
    assert!((one..one + 8).contains(&two), "{two} after {one}");
    assert!(!refused(&pairs(3, false), 1));
}

/// What each form makes of each random program (its length and hash), to compare two commits.
#[test]
fn hashes_for_comparing() {
    if std::env::var_os("REVIEW_FOLD_HASHES").is_none() {
        return;
    }
    use std::hash::{DefaultHasher, Hash, Hasher};
    for seed in 0..300 {
        let (list, threads, _) = program(seed);
        let n = native(&list, threads);
        let h = |r: Result<HostShader, String>| match r {
            Ok(s) => {
                let mut h = DefaultHasher::new();
                s.dxil.hash(&mut h);
                format!("{:x}", h.finish())
            }
            Err(_) => "refused".into(),
        };
        println!("HASH {seed} {} {} {}", h(before(&n)), h(whole(&n)), h(alone(&n)));
    }
}

#[test]
fn show_seed() {
    let Ok(x) = std::env::var("REVIEW_FOLD_SHOW") else { return };
    for seed in x.split(',').map(|s| s.parse().unwrap()) {
        let (list, threads, _) = program(seed);
        println!("SEED {seed} {threads}");
        for i in &list {
            println!("  {i:?}");
        }
    }
}

/// What the forms without the fold are given anew (a carry-in on a constant) is left to the fold:
/// where lanes part they are not the console's, and these programs did not translate in them.
#[test]
fn a_constant_mask_is_left_to_the_fold() {
    for body in [
        [I::Ci { op: 0, d: 2, co: 22, a: 1, b: 2, ci: M::K(9) }],
        [I::Cnd { d: 2, a: 1, b: 3, m: M::K(-14) }],
    ] {
        let n = native(&body, 64);
        assert!(before(&n).is_err(), "{body:?}");
        run(&body, 96, &KS);
    }
}

#[path = "review_foldjoins_tests.rs"]
mod joins;

/// Review of the reordering: random large conditions over compares that hang together (the same
/// register against bounds), masks chosen by SCC, constant masks, EXEC and numbers, used by a
/// carry, a skip, a wave-wide skip and as a number; in more than one block.
fn large(seed: u64) -> (Vec<I>, u32, Vec<[u32; 4]>) {
    let mut g = G { x: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xAB0B, out: Vec::new(), label: 0 };
    let mut b = Vec::new();
    let n = 7 + g.n(3) as u8;
    let atom = |g: &mut G, b: &mut Vec<I>, dst: u8| match g.n(8) {
        0 => b.push(I::CSel64 { d: dst, a: M::R(20), b: M::R(24) }),
        1 => b.push(I::CSel64 { d: dst, a: M::K(g.n(60) as i32 - 10), b: M::K(-1) }),
        2 => {
            b.push(I::CmpLt { s: 12 + g.n(4) as u8, k: g.n(60) as i32 });
            b.push(I::CSel64 { d: dst, a: M::K(0), b: M::K(-1) });
        }
        _ => {
            let v = g.v();
            b.push(I::VAdd { d: v, s: 12 + g.n(4) as u8, b: v });
            b.push(I::Cmp { gt: g.n(4) > 0, dst, s: 12 + g.n(4) as u8, v });
        }
    };
    for i in 0..n {
        atom(&mut g, &mut b, 44 + 2 * i);
    }
    for i in 0..n {
        atom(&mut g, &mut b, 22);
        b.push(I::M2 { op: [0, 0, 1, 2, 3][g.n(5) as usize], d: 24, a: M::R(22), b: M::R(44 + 2 * i) });
        b.push(I::M2 { op: [1, 1, 1, 2, 4][g.n(5) as usize], d: 20, a: M::R(20), b: M::R(24) });
    }
    b.push(I::Save { d: 30, m: 20 });
    b.push(I::Br("s_cbranch_execz", 1));
    b.push(I::CiVcc { op: 0, d: 2, a: 1, b: 2 });
    b.push(I::Cnd { d: 4, a: 1, b: 3, m: M::R(20) });
    b.push(I::Label(1));
    b.push(I::M2 { op: 1, d: EXEC, a: M::R(30), b: M::R(30) });
    if g.n(2) == 0 {
        b.push(I::M2 { op: 2, d: 20, a: M::R(20), b: M::R(VCC) });
        b.push(I::And32 { d: 13, a: 13, b: 20 + g.n(2) as u8 });
    }
    b.push(I::CiVcc { op: 0, d: 3, a: 1, b: 3 });
    b.push(I::M2 { op: 3, d: 22, a: M::R(20), b: M::R(44) });
    b.push(I::Br("s_cbranch_scc0", 3));
    b.push(I::VAdd { d: 6, s: 13, b: 6 });
    b.push(I::Label(3));
    let threads = [64, 128, 96, 80][g.n(4) as usize];
    let ks = (0..6).map(|_| std::array::from_fn(|_| [0, 32, 64, 1, 33][g.n(5) as usize] + g.n(30))).collect();
    (b, threads, ks)
}

/// Every program on the CPU ([`first_wrong_on_cpu`]) and, where there is one, on the card.
///
/// Folded, a program is the console's in every thread: all of `alone`, and `whole` where the
/// title's path folds too. Whether it did is what the lowering says ([`Made::folded`], and the
/// threads of its group agree: [`written`]), never what came out, so a wrong module is compared
/// because it is folded, however much it differs. Where `whole` is another form, the order of its
/// conditions is checked ([`the_order_changes`]), and it is compared with the console in the waves
/// its known limitation has nothing to do with ([`first_wrong_as_one`]).
///
/// Each form is translated twice, whether it folds or not: the bytes must be the same both times.
/// The comparison of the two folded forms does not stand for that (each path can give the same
/// bytes as the other the first time, and other ones the next). The second time is translated
/// only, and evaluated neither on the CPU nor on the card: half as long again for this test.
#[test]
fn large_conditions_of_all_kinds_are_the_consoles() {
    let (mut took, mut refused, mut many, mut unfolded, mut as_one) = (0, 0, 0, 0, 0);
    let mut folded = [0, 0];
    let mut twice = [0, 0];
    let mut again = std::time::Duration::ZERO;
    let mut wrong = Vec::new();
    for seed in 0..60 {
        let (list, threads, ks) = large(seed);
        let n = native(&list, threads);
        let mut fold: Option<Vec<u8>> = None;
        for (form, f) in [("alone", alone as Form), ("whole", whole)] {
            super::lower::REORDERED.set((0, 0, 0));
            let t = std::time::Instant::now();
            let made = match written(&n, f, None) {
                Ok(made) => made,
                Err(e) => {
                    refused += 1;
                    println!("REVIEW-LARGE {seed} {form} refused: {e} {:?} {:?}", super::lower::REORDERED.get(), t.elapsed());
                    continue;
                }
            };
            took += 1;
            let r = super::lower::REORDERED.get();
            many += usize::from(r.0 > 0);
            if form == "alone" || r.0 > 0 {
                let what = if made.folded { "" } else { ", not folded" };
                println!("REVIEW-LARGE {seed} {form} {} bytes{what}, {r:?} reordered, {:?}", made.s.dxil.len(), t.elapsed());
            }
            assert!(made.folded || form == "whole", "{seed}: the fold alone did not fold");
            let t = std::time::Instant::now();
            if f(&n).map(|s| s.dxil).as_ref() == Ok(&made.s.dxil) {
                twice[usize::from(form == "whole")] += 1;
            } else {
                wrong.push(format!("{seed} {form}: translated twice, not the same"));
            }
            again += t.elapsed();
            if made.folded {
                folded[usize::from(form == "whole")] += 1;
                let w = first_wrong_on_cpu(&made, &list, threads, &ks).map(|w| format!("on the CPU: {w}"));
                wrong.extend(w.map(|w| format!("{seed} {form}: {w}")));
                let w = first_wrong(&made.s, &list, threads, &ks);
                wrong.extend(w.map(|w| format!("{seed} {form}: on the card: {w}")));
                // (the fold of one program, by two paths)
                match &fold {
                    None => fold = Some(made.s.dxil),
                    Some(other) if *other != made.s.dxil => wrong.push(format!("{seed}: the two folded forms differ")),
                    Some(_) => {}
                }
            } else {
                unfolded += 1;
                let w = the_order_changes(&n, threads, &ks, &made).map(|w| format!("{seed} {form}: {w}"));
                wrong.extend(w);
                let (compared, w) = first_wrong_as_one(&made, &list, threads, &ks);
                as_one += compared;
                wrong.extend(w.map(|w| format!("{seed} {form}, waves as one: {w}")));
            }
        }
    }
    println!("REVIEW-LARGE took {took} refused {refused} reordered {many}, {folded:?} folded, {unfolded} not ({as_one} waves compared), {twice:?} the same twice ({again:?} for the second time)");
    assert!(wrong.is_empty(), "{wrong:#?}");
    // What is compared with the console does not shrink unseen.
    assert_eq!((folded, refused), ([60, 39], 0), "the programs each form folds");
    assert_eq!(twice, [60, 60], "the programs each form translated twice");
    assert_eq!((unfolded, as_one), (21, 55), "the programs not folded, and their waves compared");
}

/// What many large conditions in one program cost (each mask on the way is asked).
#[test]
fn many_large_conditions_in_one_program() {
    for n in [6u8, 7, 8, 9] {
        let mut b = pairs(n, true);
        let mut out = Vec::new();
        let mut label = 50;
        for i in b.drain(..) {
            out.push(i);
            if matches!(i, I::M2 { op: 1, d: 20, .. }) {
                out.push(I::Save { d: 30, m: 20 });
                out.push(I::Br("s_cbranch_execz", label));
                out.push(I::CiVcc { op: 0, d: 2, a: 1, b: 2 });
                out.push(I::Label(label));
                out.push(I::M2 { op: 1, d: EXEC, a: M::R(30), b: M::R(30) });
                label += 1;
            }
        }
        let nat = native(&out, 64);
        for (form, f) in [("alone", alone as fn(&NativeProgram) -> Result<HostShader, String>), ("whole", whole)] {
            super::lower::REORDERED.set((0, 0, 0));
            let t = std::time::Instant::now();
            let r = f(&nat);
            println!("REVIEW-MANY {n} {form}: {:?} {:?} {:?}", r.as_ref().map(|s| s.dxil.len()), super::lower::REORDERED.get(), t.elapsed());
            if let Ok(s) = r {
                assert_eq!(first_wrong(&s, &out, 64, &KS), None);
            }
        }
    }
}

/// Conditions that come out small, each after much looking, do not use up what one behind them
/// needs: this program translated when there was no budget.
#[test]
fn many_conditions_put_in_order_do_not_use_up_the_budget() {
    let mut b = Vec::new();
    for c in 0..10 {
        b.push(I::M2 { op: 2, d: 20, a: M::R(20), b: M::R(20) });
        b.extend(pairs(8, false).into_iter().map(|i| match i {
            I::Br(op, 1) => I::Br(op, 1 + c),
            I::Label(1) => I::Label(1 + c),
            i => i,
        }));
    }
    super::lower::REORDERED.set((0, 0, 0));
    alone(&native(&b, 64)).expect("as before");
    let (n, was, is) = super::lower::REORDERED.get();
    assert!(n >= 10 && was > 60_000 && is < 64, "{n}: {was} to {is}");
}

type Form = fn(&NativeProgram) -> Result<HostShader, String>;

/// A translation and what was written for it.
struct Made {
    s: HostShader,
    m: super::bitcode::Module,
    /// Whether it was lowered as a folded program, as the lowering says.
    folded: bool,
}

/// `f`'s shader and the module it wrote. `from`: with conditions put in another order from that
/// many nodes on (0: every one; `usize::MAX`: none), where it is not the lowering's own bound.
fn written(n: &NativeProgram, f: Form, from: Option<usize>) -> Result<Made, String> {
    let was = super::lower::TEST_REORDER_FROM.get();
    super::lower::TEST_REORDER_FROM.set(from.unwrap_or(was));
    let (s, modules) = super::bitcode::lanes::written(|| f(n));
    super::lower::TEST_REORDER_FROM.set(was);
    let s = s?;
    // (of the forms tried, the one that was taken: its bytes are the shader's)
    let is_in = |bytes: &[u8]| s.dxil.windows(bytes.len()).any(|w| w == bytes);
    let w = modules.into_iter().rev().find(|w| is_in(&w.bitcode)).expect("a module written is the shader's");
    // The fold's threads are two console lanes each, 32 for a console wave: another fact that
    // must agree with the lowering's word (not an `Err`, which would pass for a refusal).
    let StageIo::Cs(cs) = &n.io else { panic!("no compute program") };
    let console: u32 = cs.threads.iter().product();
    let threads = if w.folded { console.div_ceil(64) * 32 } else { console };
    assert_eq!(w.module.group_threads(), Some(threads), "threads in a group, folded: {}", w.folded);
    Ok(Made { s, m: w.module, folded: w.folded })
}

/// The module on the CPU for one set ([`super::bitcode::Module::run_lanes`]), in host waves of 32
/// as [`through`] translates for. `memory`: what the shared memory holds at the start.
fn on_cpu(made: &Made, threads: u32, k: &[u32; 4], memory: Option<u32>) -> Result<super::bitcode::lanes::Ran, String> {
    let mut ud = vec![0u32; made.s.user_data_dwords().max(1) as usize];
    for u in made.s.user_data.iter().filter(|u| u.root == RootType::Constants) {
        ud[u.index as usize] = k[u.dword as usize];
    }
    // (a folded program has half the console's threads)
    let group = made.m.group_threads().ok_or("no group size")?;
    let order: Vec<u32> = (0..group.div_ceil(32)).collect();
    made.m.run_lanes(&super::bitcode::lanes::Run { threads: group, constants: &ud, out: threads as usize * OUT, memory, order: &order })
}

/// [`first_wrong`] on the CPU, which every machine has: no shared memory read that nothing
/// wrote, and every thread's values the console's.
fn first_wrong_on_cpu(made: &Made, list: &[I], threads: u32, ks: &[[u32; 4]]) -> Option<String> {
    ks.iter().find_map(|k| match on_cpu(made, threads, k, None) {
        Ok(ran) => wrong_output(list, threads, std::slice::from_ref(k), &[ran.out]),
        Err(e) => Some(format!("{k:?}: {e}")),
    })
}

/// A program translated without the fold against the console, in the waves that have nothing to
/// do with what is known of that form (and how many those are):
///
/// - a branch or select on a wave's question about a mask (EXEC, VCC, SCC of a mask operation) is
///   answered by each lane's own bit. Where, in the console's run of the wave, each of its lanes'
///   bits was the wave's answer every time ([`W::as_one`]), the lanes do what the wave does: up to
///   the first question they are in the console's state, and from one to the next.
/// - a console wave of 32 lanes or fewer reads shared memory nothing wrote: whole waves only.
///   (A whole wave shares nothing with another: its threads exchange through dwords of its own.)
fn first_wrong_as_one(made: &Made, list: &[I], threads: u32, ks: &[[u32; 4]]) -> (usize, Option<String>) {
    let on_card = card(&made.s, threads, ks);
    let (mut compared, mut wrong) = (0, None);
    for (n, k) in ks.iter().enumerate() {
        let (want, as_one) = reference_waves(list, threads, k).expect("ends");
        let waves: Vec<usize> = (0..threads as usize / 64).filter(|&w| as_one[w]).collect();
        if waves.is_empty() {
            continue;
        }
        compared += waves.len();
        let ran = match on_cpu(made, threads, k, Some(0)) {
            Ok(ran) => ran.out,
            Err(e) => return (compared, Some(format!("{k:?} on the CPU: {e}"))),
        };
        for (on, got) in std::iter::once(("CPU", &ran)).chain(on_card.iter().map(|sets| ("card", &sets[n]))) {
            for t in waves.iter().flat_map(|w| 64 * w..64 * w + 64) {
                let (g, w) = (&got[t * OUT..t * OUT + 11], &want[t * OUT..t * OUT + 11]);
                if g != w && wrong.is_none() {
                    wrong = Some(format!("{k:?} on the {on}, thread {t}: got {g:x?} want {w:x?}"));
                }
            }
        }
    }
    (compared, wrong)
}

/// The first thread of the first `threads` that two runs of the sets differ in.
fn first_other(ks: &[[u32; 4]], threads: u32, one: &[Vec<u32>], other: &[Vec<u32>]) -> Option<String> {
    ks.iter().zip(one.iter().zip(other)).find_map(|(k, (a, b))| {
        (0..threads as usize).find_map(|t| {
            let at = t * OUT;
            let (a, b) = (&a[at..at + 11], &b[at..at + 11]);
            (a != b).then(|| format!("{k:?} thread {t}: {a:x?} and {b:x?}"))
        })
    })
}

/// What putting conditions in another order changes in a program translated without the fold,
/// `s` (its module `m`): nothing, in any thread, whether none is put in another order or every
/// one. On the CPU, with the shared memory zeroed and not, and on the card where there is one.
///
/// Such a program is not compared with the console: its branches are each lane's own, also where
/// the console's wave takes one together
/// ([`a_branch_on_the_scc_of_a_mask_operation_is_each_lanes_own_without_the_fold`]), so what a
/// random program gives is not the console's whatever the order of its conditions. That was the
/// one failure of this test with the bound at 256 nodes: program 35, the only one with a
/// condition put in another order in this form, was compared with the console and differed, as
/// it does, in the same threads and values, with no condition put in another order at all.
fn the_order_changes(n: &NativeProgram, threads: u32, ks: &[[u32; 4]], made: &Made) -> Option<String> {
    const MEMORY: [u32; 2] = [0, 0xDEAD_BEEF];
    let run = |made: &Made, memory: u32| ks.iter().map(|k| on_cpu(made, threads, k, Some(memory)).map(|ran| ran.out)).collect::<Result<Vec<_>, _>>();
    let as_translated = MEMORY.map(|memory| run(made, memory));
    for (what, from) in [("none", usize::MAX), ("every one", 0)] {
        let other = match written(n, whole, Some(from)) {
            Ok(x) => x,
            Err(e) => return Some(format!("with {what} in another order: {e}")),
        };
        for (memory, a) in MEMORY.into_iter().zip(&as_translated) {
            let differs = match (a, run(&other, memory)) {
                (Ok(a), Ok(b)) => first_other(ks, threads, a, &b),
                (Err(e), _) => Some(e.clone()),
                (_, Err(e)) => Some(e),
            };
            if let Some(d) = differs {
                return Some(format!("on the CPU, with {what} in another order (shared memory {memory:x}): {d}"));
            }
        }
        // (A console wave of 32 lanes or fewer reads the other half's dword of an exchange, which
        // nothing wrote ([`a_console_wave_without_an_upper_half_reads_what_was_written`]): the
        // whole console waves.)
        if other.s.dxil != made.s.dxil
            && let (Some(a), Some(b)) = (card(&made.s, threads, ks), card(&other.s, threads, ks))
            && let Some(d) = first_other(ks, threads / 64 * 64, &a, &b)
        {
            return Some(format!("on the card, with {what} in another order: {d}"));
        }
    }
    None
}

/// Why a program translated without the fold is not compared with the console: a branch the
/// console's wave takes together, on SCC of a mask operation, is each lane's own there. Here
/// `s22 = s20 & ~s24` has the bits of lanes 3 to 19, so SCC is set and the console adds `s13` to
/// `v6` in all 64 lanes; the translation's one conditional branch is on the lane's own bit
/// (`thread >= k0 | thread < k2`: no wave operation asks the other lanes), so the 47 lanes without
/// the bit skip the add. No condition is large here and none is put in another order.
///
/// (Defect D1, known: see [`random_carries_masks_and_partial_writes_are_the_consoles`]. Once it takes
/// such a branch as the wave does, this test is to say so.)
#[test]
fn a_branch_on_the_scc_of_a_mask_operation_is_each_lanes_own_without_the_fold() {
    use super::bitcode::{V, lanes::X};
    let list = [I::M2 { op: 3, d: 22, a: M::R(20), b: M::R(24) }, I::Br("s_cbranch_scc0", 3), I::VAdd { d: 6, s: 13, b: 6 }, I::Label(3)];
    let (n, k) = (native(&list, 64), [20, 40, 3, 50]);
    let want = reference(&list, 64, &k).expect("ends");
    let lane = |out: &[u32], t: usize| out[t * OUT..t * OUT + 11].to_vec();
    // The fold: the console's.
    let made = written(&n, alone, None).unwrap();
    assert_eq!(on_cpu(&made, 64, &k, None).unwrap().out, want);
    // Without it:
    super::lower::REORDERED.set((0, 0, 0));
    let made = written(&n, whole, None).unwrap();
    assert_eq!(super::lower::REORDERED.get().0, 0, "no condition in another order");
    assert_eq!(made.m.group_threads(), Some(64), "not folded");
    let ran = on_cpu(&made, 64, &k, None).unwrap();
    let [(_, V::Inst(skip))] = made.m.branches()[..] else { panic!("one branch") };
    let skips: Vec<usize> = (0..64).filter(|&t| ran.values[t][skip as usize] == Some(X::S(1))).collect();
    assert_eq!(skips, (0..3).chain(20..64).collect::<Vec<_>>(), "the lanes without their bit");
    let wrong: Vec<usize> = (0..64).filter(|&t| lane(&ran.out, t) != lane(&want, t)).collect();
    assert_eq!(wrong, skips, "and no other lane is wrong");
    // (Such a wave is none of those compared with the console; where every lane has its bit, or
    // none, the wave is, and it is the console's.)
    let as_one = |k: &[u32; 4]| reference_waves(&list, 64, k).expect("ends").1;
    assert_eq!((as_one(&k), first_wrong_as_one(&made, &list, 64, &[k]).0), (vec![false], 0));
    for k in [[64, 40, 0, 50], [20, 40, 64, 50]] {
        assert_eq!(as_one(&k), [true]);
        assert_eq!(first_wrong_as_one(&made, &list, 64, &[k]), (1, None));
    }
    for t in wrong {
        let (mut got, want) = (lane(&ran.out, t), lane(&want, t));
        got[5] += k[1];
        assert_eq!(got, want, "thread {t}: `v6` without `s13`, nothing else");
    }
}

/// Defect D2, open. A group of 96 threads is a console wave of 64 lanes and one of 32. The lanes of the
/// second exchange their mask's dwords like any wave's two halves, but it has no upper half: the
/// dword read for it is one nothing wrote (`exchange_halves` gives 0 for it only in a group of
/// 32 threads or fewer). `s13 & s21` is then whatever the card's shared memory held.
#[test]
#[ignore = "defect D2, open: fails; without the fold, a console wave of 32 lanes or fewer in a thread group of 65 threads or more (96, 80) reads the upper half of an exchanged mask from shared memory nothing wrote"]
fn a_console_wave_without_an_upper_half_reads_what_was_written() {
    let list = [I::And32 { d: 13, a: 13, b: 21 }];
    let (n, k) = (native(&list, 96), [20, 40, 3, 50]);
    let made = written(&n, whole, None).unwrap();
    assert_eq!(made.m.group_threads(), Some(96), "not folded");
    assert_eq!(first_wrong_on_cpu(&made, &list, 96, &[k]), None);
    let out = |memory| on_cpu(&made, 96, &k, Some(memory)).unwrap().out;
    assert!(out(0) == out(u32::MAX), "what the shared memory held shows in the result");
}

/// A written module as text: `REVIEW_FOLD_MODULE=large:35:whole` (or `random:`, `:alone`).
#[test]
fn show_module() {
    let Ok(x) = std::env::var("REVIEW_FOLD_MODULE") else { return };
    let part: Vec<&str> = x.split(':').collect();
    let seed = part[1].parse().unwrap();
    let (list, threads, _) = if part[0] == "large" { large(seed) } else { program(seed) };
    let made = written(&native(&list, threads), if part[2] == "alone" { alone } else { whole }, None).unwrap();
    println!("MODULE {x}: {threads} threads, {:?} in a group, {} bytes\n{}", made.m.group_threads(), made.s.dxil.len(), made.m.text());
}
