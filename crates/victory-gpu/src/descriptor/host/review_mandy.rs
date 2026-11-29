//! Review of 65011c31b, 6b9f6c215 and 523aa2df7, without a card.
use super::*;

/// Full lists, many times over, as a run that never takes them fills them:
/// every change is covered, the list stays within its cap, and one making of
/// room takes well under a frame.
#[test]
fn a_list_at_its_cap_stays_quick_and_whole() {
    let mut seed = 1u64;
    let mut ranges: Vec<(u64, u64)> = Vec::new();
    let mut some = Vec::new();
    let mut longest = std::time::Duration::ZERO;
    for n in 0..1_000_000u64 {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        let at = (seed >> 30 & 0x3_ffff) << 16;
        if ranges.len() >= CHANGES_MOST {
            let began = std::time::Instant::now();
            compact(&mut ranges, CHANGES_MOST);
            longest = longest.max(began.elapsed());
            assert!(ranges.len() <= CHANGES_MOST / 2);
        }
        ranges.push((at, at + 0x1000));
        if n.is_multiple_of(997) {
            some.push(at);
        }
    }
    join(&mut ranges);
    for at in some {
        let i = ranges.partition_point(|r| r.0 <= at);
        assert!(i > 0 && ranges[i - 1].1 >= at + 0x1000, "{at:#x} lost");
    }
    eprintln!("the longest making of room: {longest:?}");
    assert!(longest.as_millis() < 200, "{longest:?}");
}

/// A hold of a newer write is not ended by what a pass tells of the older
/// one; done and written again end it as before.
#[test]
fn only_the_holds_own_write_ends_it() {
    let mut q = TextureQueue::default();
    q.written(1, 0, 0, false);
    let (_, old) = q.due(0, 1)[0];
    q.written(1, 0, 0, false);
    let (_, new) = q.due(0, 1)[0];
    assert_ne!(old, new);
    q.hold(1, new, 100);
    q.recheck(1, old, 3, (16, 8), 1, 0, 0);
    q.later(1, old, 3, 8);
    q.partly(1, old, 3, 4);
    assert_eq!(q.room(1), 1, "the newer write still waits for room");
    q.hold(1, new, 100);
    q.done(1, new);
    assert_eq!(q.room(2), 0);
    assert!(q.due(1000, 4).is_empty());
}

/// The waits of a slot that was held are its own from then on: rooms that
/// come and go every frame take none of its looks.
#[test]
fn rooms_take_none_of_a_slots_looks() {
    let mut q = TextureQueue::default();
    q.written(1, 0, 0, false);
    let (slot, write) = q.due(0, 1)[0];
    q.hold(slot, write, 40);
    assert_eq!(q.room(1), 1);
    q.hold(slot, write, 40);
    q.recheck(slot, write, 30, (16, 8), 1, 0, 0);
    for frame in 2..30 {
        q.room(frame);
        assert!(q.due(frame, 4).is_empty(), "looked at in frame {frame}");
    }
    assert_eq!(q.due(30, 4).len(), 1);
}

/// Every view of a copy of the levels from `base` on names the levels the
/// title's view and the copy share, if any.
#[test]
fn a_view_shows_the_levels_it_and_the_copy_share() {
    for (base, own) in [(1u32, 1u32), (2, 5), (3, 8)] {
        for first in 0..12u32 {
            for levels in 1..12u32 {
                for array in [false, true] {
                    let mut desc = srv_desc(&[98, if array { 5 } else { 4 }, 5768, 0, first, levels, 0, 1, 0, 0]);
                    from_base(&mut desc, base, own);
                    // SAFETY: the member its dimension says.
                    let (most, n) = unsafe {
                        if array {
                            (desc.Anonymous.Texture2DArray.MostDetailedMip, desc.Anonymous.Texture2DArray.MipLevels)
                        } else {
                            (desc.Anonymous.Texture2D.MostDetailedMip, desc.Anonymous.Texture2D.MipLevels)
                        }
                    };
                    let from = first.max(base);
                    let to = (first + levels).min(base + own);
                    if from < to {
                        assert_eq!((most + base, n), (from, to - from), "{base}+{own}: {first}+{levels} {array}");
                    }
                    assert!(n >= 1 && most + n <= own);
                }
            }
        }
    }
}
