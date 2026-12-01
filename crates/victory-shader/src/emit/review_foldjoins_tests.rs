//! Review of the joins filled at the end (`Lower::fill_phis`): random programs of scalar tests,
//! lane masks they choose and mask dwords joined behind scalar skips, against the interpreter,
//! and the same bytes each time.

use super::{G, I, KS, M, MASKS, alone, first_wrong, native, reference, whole};

/// What is wrong with `list` folded, seen three times, on another device each (other programs on
/// the card may take a device away or keep it busy past the time `card` gives).
fn bad(list: &[I], threads: u32, ks: &[[u32; 4]], s: &super::HostShader) -> Option<String> {
    let mut last = None;
    for again in [false, true, true] {
        let look = || first_wrong(s, list, threads, ks);
        // (a device is the thread's: another one needs another thread)
        let seen = if again {
            std::thread::scope(|t| t.spawn(look).join())
        } else {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(look))
        };
        last = Some(match seen {
            Ok(None) => return None,
            Ok(Some(b)) => b,
            Err(e) => e.downcast_ref::<String>().cloned().unwrap_or_default(),
        });
    }
    last
}

fn run(list: &[I], threads: u32, ks: &[[u32; 4]]) {
    let s = alone(&native(list, threads)).unwrap_or_else(|e| panic!("fold: {e}"));
    if let Some(b) = bad(list, threads, ks, &s) {
        panic!("fold: {b}");
    }
}

const SKIP: [&str; 2] = ["s_cbranch_scc1", "s_cbranch_scc0"];

/// Scalar code for the most part: SCC of mask operations and of tests, masks chosen by SCC, dwords
/// of masks, each behind skips and loops.
fn item(g: &mut G, depth: u8) {
    let kind = g.n(if depth < 4 { 18 } else { 11 });
    let i = match kind {
        0 => I::Cmp { gt: g.n(3) > 0, dst: g.m(), s: g.n(4) as u8, v: g.r() },
        1 | 2 => I::M2 { op: g.n(5) as usize, d: g.m(), a: g.ms(), b: g.ms() },
        3 | 4 => I::CSel64 { d: g.m(), a: g.ms(), b: g.ms() },
        5 | 6 => I::And32 { d: g.sd(), a: g.s(), b: g.m() + g.n(2) as u8 },
        7 => I::CSel { d: g.sd(), a: g.s(), b: g.n(4) as u8 },
        8 => I::CmpLt { s: if g.n(2) == 0 { g.s() } else { g.n(4) as u8 }, k: g.n(60) as i32 },
        9 => I::VAdd { d: g.v(), s: g.s(), b: g.r() },
        10 => I::Cnd { d: g.v(), a: g.r(), b: g.r(), m: M::R(g.m()) },
        _ => return nest(g, depth),
    };
    g.out.push(i);
}

fn body(g: &mut G, depth: u8) {
    for _ in 0..1 + g.n(3) {
        item(g, depth + 1);
    }
}

fn nest(g: &mut G, depth: u8) {
    g.label += 2;
    let (a, b) = (g.label, g.label + 1);
    let count = 40 + 2 * depth;
    match g.n(6) {
        0..=3 => {
            if g.n(2) == 0 {
                let (s, k) = (g.n(4) as u8, g.n(60) as i32);
                g.out.push(I::CmpLt { s, k });
            }
            let name = SKIP[g.n(2) as usize];
            g.out.push(I::Br(name, a));
            body(g, depth);
            if g.n(3) == 0 {
                g.out.push(I::Br("s_branch", b));
                g.out.push(I::Label(a));
                body(g, depth);
                g.out.push(I::Label(b));
            } else {
                g.out.push(I::Label(a));
            }
        }
        4 => {
            let (save, m) = (60 + 2 * depth, g.m());
            g.out.push(I::Save { d: save, m });
            g.out.push(I::Br("s_cbranch_execz", a));
            body(g, depth);
            g.out.push(I::Label(a));
            g.out.push(I::M2 { op: 1, d: 126, a: M::R(save), b: M::R(save) });
        }
        _ => {
            let n = 2 + g.n(3) as i32;
            g.out.push(I::M2 { op: 2, d: count, a: M::R(count), b: M::R(count) });
            g.out.push(I::Label(a));
            body(g, depth);
            g.out.push(I::Add { d: count, k: 1 });
            g.out.push(I::CmpLt { s: count, k: n });
            g.out.push(I::Br("s_cbranch_scc1", a));
        }
    }
}

fn program(seed: u64) -> (Vec<I>, u32, Vec<[u32; 4]>) {
    let mut g = G { x: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x1013, out: Vec::new(), label: 0 };
    let threads = [64, 64, 128, 96][g.n(4) as usize];
    for _ in 0..5 + g.n(6) {
        item(&mut g, 0);
    }
    let ks = (0..8).map(|_| std::array::from_fn(|_| [0, 32, 64, 1, 33][g.n(5) as usize] + g.n(2) * g.n(30))).collect();
    (g.out, threads, ks)
}

/// Every one that folds without a silent zero is the console's; translated twice, the same bytes.
#[test]
fn random_joins_of_tests_masks_and_dwords_are_the_consoles() {
    let count = std::env::var("REVIEW_JOINS_COUNT").ok().and_then(|c| c.parse().ok()).unwrap_or(if cfg!(windows) { 150 } else { 100 });
    let mut tally: std::collections::BTreeMap<String, u32> = Default::default();
    let mut wrong = Vec::new();
    for seed in 0..count {
        let (list, threads, ks) = program(seed);
        if ks.iter().any(|k| reference(&list, threads, k).is_none()) {
            continue;
        }
        let n = native(&list, threads);
        let zeros = super::super::folded_with_zeros();
        let s = alone(&n);
        let zeros = super::super::folded_with_zeros() != zeros;
        let what = match s {
            Err(e) if e == "PANIC" => {
                wrong.push(format!("seed {seed} panics"));
                "PANIC".into()
            }
            Err(e) => format!("refused: {}", e.split_whitespace().filter(|w| !w.contains("0x")).collect::<Vec<_>>().join(" ")),
            Ok(s) => {
                if alone(&n).map(|s| s.dxil).as_ref() != Ok(&s.dxil) {
                    wrong.push(format!("seed {seed}: other bytes the second time"));
                }
                match bad(&list, threads, &ks, &s) {
                    None => format!("right (or not run), with zeros: {zeros}"),
                    Some(b) => {
                        if !zeros {
                            wrong.push(format!("seed {seed} {threads} threads {b}"));
                        }
                        format!("WRONG, with zeros: {zeros}")
                    }
                }
            }
        };
        *tally.entry(what).or_default() += 1;
    }
    for (k, n) in &tally {
        println!("JOINS {n:4} {k}");
    }
    for w in wrong.iter().take(20) {
        println!("JOINS BAD {w}");
    }
    assert!(wrong.is_empty(), "{} wrong, the first: {}", wrong.len(), wrong[0]);
}

/// A chain: the ballot a join of numbers asks for reads a mask join chosen by a test, which joins
/// the SCC of a mask join chosen by another such test. One round of filling after another.
#[test]
fn a_chain_of_late_joins_is_filled_to_its_end() {
    let links = |n: u32| {
        let mut l = Vec::new();
        let mut label = 0;
        // (registers of their own: the end reads the lanes' bits of MASKS)
        let mut from = MASKS[0];
        for k in 0..n {
            let to = 50 + 2 * k as u8;
            label += 2;
            l.extend([
                I::CmpLt { s: (k % 4) as u8, k: 30 },
                I::Br("s_cbranch_scc1", label),
                I::M2 { op: 0, d: 48, a: M::R(from), b: M::R(22) },
                I::Label(label), // SCC: a test or "some lane"
                // (the mask before comes in by that SCC alone: a round of filling for each link)
                I::CSel64 { d: to, a: M::R(20), b: M::R(24) },
                I::CmpLt { s: ((k + 1) % 4) as u8, k: 20 },
                I::Br("s_cbranch_scc1", label + 1),
                I::M2 { op: 2, d: to, a: M::R(to), b: M::R(22) },
                I::Label(label + 1), // `to`: a join of masks
            ]);
            from = to;
        }
        l.extend([
            I::CmpLt { s: 3, k: 7 },
            I::Br("s_cbranch_scc1", 99),
            I::And32 { d: 13, a: from, b: from },
            I::And32 { d: 12, a: from + 1, b: from + 1 },
            I::Label(99), // s12, s13: numbers or a mask's dwords
        ]);
        l
    };
    let mut ks: Vec<[u32; 4]> = KS.to_vec();
    ks.extend([[u32::MAX; 4], [10, 0, u32::MAX, 9], [0, 0, 63, 40], [31, 25, 20, 7]]);
    for n in 1..6 {
        run(&links(n), 64, &ks);
        run(&links(n), 96, &ks);
    }
}

/// The same behind a loop: the late joins take over a back edge what the pass before left.
#[test]
fn late_joins_over_a_back_edge_have_the_pass_befores_values() {
    let list = [
        I::M2 { op: 2, d: 40, a: M::R(40), b: M::R(40) },
        I::M2 { op: 1, d: 50, a: M::R(20), b: M::R(20) },
        I::Label(1), // s50: a join of masks over the back edge
        I::CmpLt { s: 1, k: 30 },
        I::Br("s_cbranch_scc1", 2),
        I::M2 { op: 0, d: 48, a: M::R(50), b: M::R(106) },
        I::Label(2),
        I::CSel64 { d: 50, a: M::R(22), b: M::R(50) },
        I::CmpLt { s: 2, k: 40 },
        I::Br("s_cbranch_scc1", 3),
        I::M2 { op: 2, d: 50, a: M::R(50), b: M::R(24) },
        I::Label(3),
        I::CmpLt { s: 3, k: 20 },
        I::Br("s_cbranch_scc1", 4),
        I::And32 { d: 12, a: 13, b: 50 },
        I::And32 { d: 14, a: 15, b: 51 },
        I::Label(4),
        I::Add { d: 40, k: 1 },
        I::CmpLt { s: 40, k: 3 },
        I::Br("s_cbranch_scc1", 1),
    ];
    let mut ks: Vec<[u32; 4]> = KS.to_vec();
    ks.extend([[u32::MAX; 4], [10, 0, u32::MAX, 9], [0, 0, 63, 40], [31, 25, 20, 7], [64, 40, 33, 60]]);
    run(&list, 64, &ks);
    run(&list, 128, &ks);
}

/// The title's whole path gives the same bytes twice for a program with late joins, and nothing
/// of it is lost on the way.
#[test]
fn the_title_path_is_the_same_twice() {
    for seed in 0..60 {
        let (list, threads, _) = program(seed);
        let n = native(&list, threads);
        let (a, b) = (whole(&n).map(|s| s.dxil), whole(&n).map(|s| s.dxil));
        assert!(a == b, "seed {seed}");
        assert!(a != Err("PANIC".to_string()), "seed {seed}");
    }
}

const LEAST: [I; 7] = [
    I::Br("s_cbranch_scc1", 4),
    I::CSel64 { d: 20, a: M::R(106), b: M::R(22) },
    I::Label(4),
    I::M2 { op: 2, d: 22, a: M::R(20), b: M::K(48) },
    I::Br("s_cbranch_scc1", 10),
    I::Cmp { gt: true, dst: 106, s: 0, v: 2 },
    I::Label(10),
];
const JOINS_SEEDS: [u64; 25] = [
    120, 261, 345, 467, 478, 661, 794, 832, 952, 1057, 1120, 1155, 1205, 1310, 1349, 1382, 1470, 1553, 1588,
    1625, 1647, 1676, 1761, 1792, 1967,
];
const CARRIES_SEEDS: [u64; 4] = [223, 287, 376, 593];

/// Programs an RTX 2080 Ti (driver 621.40) gave other values for than the console, seed 120 at its
/// least first, while an RTX 3070 (610.88) gave the console's: a boolean select with a constant
/// arm, behind `s_cbranch_scc` on "some lane" of a mask operation on a join of masks.
#[test]
fn masks_chosen_by_a_test_are_the_consoles_on_every_card() {
    let mut ks: Vec<[u32; 4]> = KS.to_vec();
    ks.extend([[0, 33, 42, 40], [33, 0, 42, 40], [0, 0, 1, 64]]);
    run(&LEAST, 64, &ks);
    run(&LEAST, 128, &ks);
    for seed in JOINS_SEEDS {
        let (list, threads, ks) = program(seed);
        run(&list, threads, &ks);
    }
    // of `random_carries_masks_and_partial_writes_are_the_consoles`
    for seed in CARRIES_SEEDS {
        let (list, threads, ks) = super::program(seed);
        run(&list, threads, &ks);
    }
    // the same without the clean-up, where these were wrong too
    super::super::with_shader_opt(0, || {
        for seed in [261, 467, 478, 832, 1310, 1349, 1382, 1588, 1676, 1792] {
            let (list, threads, ks) = program(seed);
            run(&list, threads, &ks);
        }
    });
}

/// Replace literal arms by lane-index comparisons that NVIDIA folds back to constants.
#[test]
fn masks_chosen_with_foldable_lane_index_arms_are_the_consoles() {
    use crate::emit::bitcode::{BOOL_SELECTS_WRITTEN, opt::FOLDABLE_SELECT_ARMS};
    let cases = std::iter::once((LEAST.to_vec(), 64, vec![[0, 33, 42, 40]]))
        .chain(JOINS_SEEDS.map(program))
        .chain(CARRIES_SEEDS.map(super::program));
    let programs = 1 + JOINS_SEEDS.len() + CARRIES_SEEDS.len();
    let mut injected = 0;
    let mut gpu_programs = 0;
    for (program, (list, threads, ks)) in cases.enumerate() {
        FOLDABLE_SELECT_ARMS.set(Some(0));
        BOOL_SELECTS_WRITTEN.set(0);
        let shader = alone(&native(&list, threads));
        injected += FOLDABLE_SELECT_ARMS.replace(None).expect("enabled");
        assert_eq!(BOOL_SELECTS_WRITTEN.get(), 0);
        let shader = shader.unwrap_or_else(|e| panic!("program {program} refused: {e}"));
        if let Some(got) = super::card(&shader, threads, &ks) {
            assert_eq!(
                super::wrong_output(&list, threads, &ks, &got),
                None,
                "program {program}"
            );
            gpu_programs += 1;
        }
    }
    assert!(injected > 0, "no lane-index arms reached the final pass");
    assert!(gpu_programs == 0 || gpu_programs == programs);
    println!(
        "Lane-index arms: {injected} selects lowered in {programs} programs, {gpu_programs} correct on GPU"
    );
}

/// Whichever passes run, alone or in the title's path, no serialized select returns i1.
#[test]
fn no_module_is_written_with_a_boolean_select() {
    use crate::emit::bitcode::opt::{ALL, DEAD, DEFAULT, FOLD};
    use crate::emit::bitcode::BOOL_SELECTS_WRITTEN;
    let mut all: Vec<_> = (0..40).chain([120, 261, 467, 832, 1310, 1967]).map(program).collect();
    all.extend(CARRIES_SEEDS.map(super::program));
    for passes in [None, Some(0), Some(DEAD), Some(FOLD), Some(DEFAULT), Some(ALL)] {
        let (mut written, mut made) = (0, 0);
        for (list, threads, _) in &all {
            let n = native(list, *threads);
            for form in [alone, whole] {
                BOOL_SELECTS_WRITTEN.set(0);
                let s = match passes {
                    None => form(&n),
                    Some(p) => super::super::with_shader_opt(p, || form(&n)),
                };
                made += usize::from(s.is_ok());
                written += BOOL_SELECTS_WRITTEN.get();
            }
        }
        assert!(made > all.len(), "{made} programs");
        assert_eq!(written, 0, "passes {passes:?}");
    }
}
