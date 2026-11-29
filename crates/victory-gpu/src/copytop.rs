//! Which title memory the submissions' copies are of (`VICTORY_COPY_TOP=1`;
//! off by default): with the frame rate's line, the host copies that cost the
//! most time to bring up to date and those that took the most bytes, per
//! frame. The frame line has only their sums (18 to 27 ms for 60 to 78 MB in
//! the run of 2026-11-29): this names the buffers a faster path would be for.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// How many are named, by time and by bytes.
const NAMED: usize = 12;

/// Host copies kept between two lines; the rest are summed as one.
const MOST: usize = 1 << 16;

/// Of one copy since the last line.
#[derive(Clone, Copy, Default)]
struct Cost {
    ns: u64,
    bytes: u64,
    times: u64,
    asked: u64,
    card: bool,
}

/// By the copy's title start and length (0, 0: the rest).
type Table = HashMap<(u64, u64), Cost>;

static TABLE: Mutex<Option<Table>> = Mutex::new(None);

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_COPY_TOP").is_some_and(|v| v == "1"))
}

/// The copy of `(start, len)` (in the card's memory or not) was brought up to
/// date over `asked` bytes: `bytes` of them were copied, in `ns`.
pub(crate) fn note(copy: (u64, u64), card: bool, asked: u64, bytes: u64, ns: u64) {
    let mut table = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    add(table.get_or_insert_default(), copy, card, [asked, bytes, ns]);
}

fn add(table: &mut Table, copy: (u64, u64), card: bool, [asked, bytes, ns]: [u64; 3]) {
    let known = table.len() < MOST || table.contains_key(&copy);
    let cost = table.entry(if known { copy } else { (0, 0) }).or_default();
    cost.ns += ns;
    cost.bytes += bytes;
    cost.times += 1;
    cost.asked += asked;
    cost.card = card;
}

/// The first `most` copies in the order of `by`, and the share of all they
/// make together (percent).
fn top(table: &Table, most: usize, by: fn(&Cost) -> u64) -> (Vec<((u64, u64), Cost)>, u64) {
    let mut all: Vec<_> = table.iter().map(|(k, v)| (*k, *v)).collect();
    all.sort_by_key(|&(at, ref c)| (std::cmp::Reverse(by(c)), at));
    let whole: u64 = all.iter().map(|(_, c)| by(c)).sum();
    all.truncate(most);
    let part: u64 = all.iter().map(|(_, c)| by(c)).sum();
    (all, part * 100 / whole.max(1))
}

fn text(named: &[((u64, u64), Cost)], frames: f64) -> String {
    let one = |((start, len), c): &((u64, u64), Cost)| {
        format!(
            "{start:#x}+{len:#x} ({}) {:.2} ms {:.2} MB of {:.1} asked in {:.1}",
            if c.card { "card" } else { "PC" },
            c.ns as f64 / 1e6 / frames,
            c.bytes as f64 / 1e6 / frames,
            c.asked as f64 / 1e6 / frames,
            c.times as f64 / frames
        )
    };
    named.iter().map(one).collect::<Vec<_>>().join("; ")
}

/// The lines, with the frame rate's.
pub(crate) fn line(frames: f64) {
    if !on() {
        return;
    }
    let Some(table) = TABLE.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    for (what, by) in [("time (all threads' sum)", (|c| c.ns) as fn(&Cost) -> u64), ("bytes copied", |c| c.bytes)] {
        let (named, share) = top(&table, NAMED, by);
        tracing::info!(
            "copies of title memory per frame, the first {} of {} by {what}, {share} % of all (VICTORY_COPY_TOP=1): {}",
            named.len(),
            table.len(),
            text(&named, frames.max(1.0))
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_costliest_copies_are_named() {
        let mut table = Table::new();
        for i in 0..20u64 {
            add(&mut table, (i << 16, 0x1000), i % 2 == 0, [4096, i * 100, 1_000_000 * (20 - i)]);
        }
        add(&mut table, (0, 0x1000), true, [4096, 0, 1_000_000]);
        let (by_time, share) = top(&table, 2, |c| c.ns);
        assert_eq!(by_time.iter().map(|c| c.0.0).collect::<Vec<_>>(), [0, 1 << 16]);
        assert_eq!((by_time[0].1.times, by_time[0].1.asked), (2, 8192));
        assert_eq!(share, (21 + 19) * 100 / 211);
        let (by_bytes, _) = top(&table, 1, |c| c.bytes);
        assert_eq!(by_bytes[0].0.0, 19 << 16);
        assert_eq!(text(&by_time[..1], 2.0), "0x0+0x1000 (card) 10.50 ms 0.00 MB of 0.0 asked in 1.0");
    }

    #[test]
    fn the_rest_is_one_when_there_are_too_many() {
        let mut table = Table::new();
        for i in 1..=MOST as u64 + 5 {
            add(&mut table, (i, 1), false, [1, 1, 1]);
        }
        assert_eq!(table.len(), MOST + 1);
        assert_eq!(table[&(0, 0)].times, 5);
        add(&mut table, (1, 1), false, [1, 1, 1]);
        assert_eq!(table[&(1, 1)].times, 2);
    }
}
