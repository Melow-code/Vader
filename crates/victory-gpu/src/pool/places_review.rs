//! Review of work/neo-room merged with the pools that give pieces back behind
//! submissions: places against a plain model of every 4 KiB.
use super::places::{KEEP, WIDE};
use super::*;

/// Blocks of textures there are now.
pub(crate) fn blocks() -> usize {
    lock(&TEXTURES).blocks()
}

const UNIT: u64 = 4 << 10;
const UNITS: usize = (BLOCK / UNIT) as usize;
/// Submission numbers no test's card reaches: what waits for one of these
/// comes back when the model says so.
const FAR: u64 = 1 << 40;

#[derive(Clone, Copy, PartialEq)]
enum Is {
    Free,
    Held,
    Resting,
}

struct Plain {
    blocks: Vec<Option<(Vec<Is>, u64)>>,
    resting: VecDeque<(u64, u64, Piece)>,
}

impl Plain {
    fn set(&mut self, p: Piece, is: Is, was: Is) {
        let (units, _) = self.blocks[p.block].as_mut().expect("a piece of a block there is");
        for u in &mut units[(p.start / UNIT) as usize..((p.start + p.len) / UNIT) as usize] {
            assert!(*u == was, "{p:?}: not what the model says");
            *u = is;
        }
    }

    fn rested(&mut self, now: u64, finished: u64) {
        while let Some(&(at, behind, p)) = self.resting.front()
            && at + REST <= now
            && behind <= finished
        {
            self.resting.pop_front();
            self.set(p, Is::Free, Is::Resting);
        }
    }

    /// Runs of free units of block `i`: start and bytes.
    fn runs(&self, i: usize) -> Vec<(u64, u64)> {
        let Some((units, _)) = &self.blocks[i] else { return Vec::new() };
        let mut out: Vec<(u64, u64)> = Vec::new();
        for (u, is) in units.iter().enumerate() {
            let at = u as u64 * UNIT;
            match out.last_mut() {
                _ if *is != Is::Free => {}
                Some((start, len)) if *start + *len == at => *len += UNIT,
                _ => out.push((at, UNIT)),
            }
        }
        out
    }

    /// Where the rule puts `len` bytes: the smallest run that holds them of a
    /// ripe block with something in it, and what must stay.
    fn place(&self, len: u64, align: u64, ripe: Ripe) -> Option<(usize, u64)> {
        let mut runs = Vec::new();
        for i in 0..self.blocks.len() {
            let Some((units, made)) = &self.blocks[i] else { continue };
            if (ripe.ahead == 0 || *made <= ripe.finished) && units.iter().any(|&u| u != Is::Free) {
                runs.extend(self.runs(i).into_iter().map(|(start, size)| (size, i, start)));
            }
        }
        let free: u64 = runs.iter().map(|r| r.0).sum();
        let wide: u64 = runs.iter().map(|r| r.0).filter(|&s| s >= WIDE).sum();
        let (size, i, start) = runs.into_iter().filter(|r| r.2.next_multiple_of(align) + len <= r.2 + r.0).min()?;
        let keep = if len < WIDE { KEEP } else { KEEP / 2 };
        if free - len < keep || (size >= WIDE && wide - size < keep) {
            return None;
        }
        Some((i, start.next_multiple_of(align)))
    }
}

/// Cuts with and without the rule, pieces back behind submissions, blocks
/// that ripen and go, 60,000 steps under four seeds: every piece is where the
/// model puts it, in memory that is free, aligned, of a ripe block in use;
/// the rule makes no block.
#[test]
fn places_are_the_models() {
    let mut totals = [0u64; 5];
    for seed in [1u64, 2, 3, 4] {
        let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut random = move |n: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % n
        };
        let mut pool: Pool<u32> = Pool::new(SPARE_KEPT);
        let mut plain = Plain { blocks: Vec::new(), resting: VecDeque::new() };
        let mut held: Vec<Piece> = Vec::new();
        let (mut now, mut begun) = (10u64, FAR + 10);
        let mut finished = FAR + 8;
        let sync = |pool: &Pool<u32>, plain: &mut Plain| {
            for (i, block) in pool.blocks.iter().enumerate() {
                if i == plain.blocks.len() {
                    plain.blocks.push(None);
                }
                match (block, &mut plain.blocks[i]) {
                    (Some(b), p @ None) => *p = Some((vec![Is::Free; UNITS], b.made)),
                    (None, p @ Some(_)) => {
                        assert!(p.as_ref().unwrap().0.iter().all(|&u| u == Is::Free), "a block let go with a piece in it");
                        *p = None;
                    }
                    _ => {}
                }
            }
        };
        for step in 0..15_000u32 {
            now += random(6);
            // (Filled to some 20 blocks first, then up and down.)
            let filling = step < 2_500;
            if random(8) == 0 {
                begun += 1;
            }
            if finished < begun && random(8) == 0 {
                finished += 1 + random(begun - finished);
            }
            pool.reclaim_finished(now, finished, SPARE_KEPT, false);
            plain.rested(now, finished);
            sync(&pool, &mut plain);
            let ripe = Ripe { started: begun, finished, ahead: 2 };
            let align = if random(2) == 0 { UNIT } else { 16 * UNIT };
            let len = match random(20) {
                0 => (1 + random(16)) << 20,
                1..5 => (1 + random(20)) * 16 * UNIT,
                _ => (1 + random(16)) * align,
            };
            match random(10) {
                0..4 if !filling => {
                    let model = plain.place(len, align, ripe);
                    let count = pool.blocks();
                    // (Its own look at what rested goes by the process' card,
                    // which is behind `FAR`.)
                    let got = pool.cut_placed(len, align, now, ripe);
                    assert_eq!(pool.blocks(), count);
                    if got.is_none() && model.is_some() {
                        // Only as it found none before and nothing came free:
                        // found at the next submission that finishes.
                        totals[2] += 1;
                        let later = pool.cut_placed(len, align, now, Ripe { finished: finished + (1 << 20), ..ripe });
                        // (All blocks are ripe then: put back if it is not the model's.)
                        if let Some((i, start)) = later {
                            pool.blocks[i].as_mut().unwrap().free.give(start, len);
                        }
                        assert!(later.is_some());
                        continue;
                    }
                    assert_eq!(got, model, "{len} at {align}");
                    if let Some((i, start)) = got {
                        assert!(start.is_multiple_of(align) && start + len <= BLOCK);
                        let (piece, ..) = pool.taken(i, start, len, ripe).unwrap();
                        plain.set(piece, Is::Held, Is::Free);
                        held.push(piece);
                        totals[0] += 1;
                    } else {
                        totals[1] += 1;
                    }
                }
                4..7 => {
                    if filling || held.iter().map(|p| p.len).sum::<u64>() < 18 * BLOCK {
                        let (piece, ..) = pool.take_ripe(len.max(16 * UNIT), align, now, ripe, || Some(0)).unwrap();
                        sync(&pool, &mut plain);
                        plain.set(piece, Is::Held, Is::Free);
                        held.push(piece);
                        totals[3] += 1;
                    }
                }
                _ if !held.is_empty() && (!filling || random(3) == 0) => {
                    let piece = held.swap_remove(random(held.len() as u64) as usize);
                    pool.give_behind(piece, now, begun);
                    plain.resting.push_back((now, begun, piece));
                    plain.set(piece, Is::Resting, Is::Held);
                    totals[4] += 1;
                }
                _ => {}
            }
        }
        // What is free in the pool is what is free in the model.
        for (i, block) in pool.blocks.iter().enumerate() {
            if let Some(block) = block {
                assert_eq!(block.free.0.iter().map(|(&a, &b)| (a, b)).collect::<Vec<_>>(), plain.runs(i));
            }
        }
    }
    eprintln!("REVIEW placed, none, kept from looking again, taken, given back: {totals:?}");
    assert!(totals[0] > 2_000 && totals[1] > 200 && totals[4] > 5_000, "{totals:?}");
}

/// A piece that comes back behind a submission is no place until that has
/// finished, however long it rests.
#[test]
fn a_piece_behind_a_submission_is_no_place() {
    let mut pool: Pool<u32> = Pool::new(SPARE_KEPT);
    for i in 0..3 {
        pool.add(i, 0);
        assert!(pool.blocks[i as usize].as_mut().unwrap().free.take(BLOCK, 1).is_some());
    }
    pool.give_behind(Piece { block: 1, start: 0, len: BLOCK - (1 << 20) }, 0, FAR);
    pool.give_behind(Piece { block: 2, start: 0, len: 32 << 20 }, 0, FAR);
    for now in [REST, 100 * REST, 1_000_000_000] {
        assert_eq!(pool.cut_placed(1 << 20, UNIT, now, Ripe::ALL), None);
    }
    pool.reclaim_finished(1_000_000_000, FAR, SPARE_KEPT, false);
    assert_eq!(pool.cut_placed(1 << 20, UNIT, 1_000_000_000, Ripe::ALL), Some((2, 0)));
}

/// What a look costs when nothing fits, in blocks as broken up as the stats
/// of a run (1,655 ranges in 57 blocks) and ten times that; under the lock.
#[test]
fn what_a_look_costs() {
    for ranges in [1_655u64, 16_550] {
        let mut pool: Pool<u32> = Pool::new(SPARE_KEPT);
        for i in 0..57usize {
            pool.add(i as u32, 0);
            let free = &mut pool.blocks[i].as_mut().unwrap().free;
            assert!(free.take(BLOCK, 1).is_some());
            for k in 0..ranges / 57 {
                free.give(k * 2 * 64 * UNIT % BLOCK, UNIT);
            }
        }
        let began = std::time::Instant::now();
        for n in 0..1_000u64 {
            // (Another submission finished: looked for again.)
            let ripe = Ripe { started: n, finished: n, ahead: 2 };
            assert_eq!(pool.cut_placed(1 << 20, UNIT, 0, ripe), None);
        }
        let look = began.elapsed() / 1_000;
        let ripe = Ripe { started: 999, finished: 999, ahead: 2 };
        let began = std::time::Instant::now();
        for _ in 0..1_000 {
            assert_eq!(pool.cut_placed(1 << 20, UNIT, 0, ripe), None);
        }
        eprintln!("REVIEW a look over {ranges} ranges takes {look:?}, one known to find none {:?}", began.elapsed() / 1_000);
        assert!(look < std::time::Duration::from_millis(50));
    }
}
