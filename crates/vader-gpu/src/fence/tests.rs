use super::*;
use crate::abi::object::slot;

#[test]
fn a_signal_with_nothing_ahead_is_stored_at_once() {
    let mut order = Order::<&str>::default();
    assert_eq!(order.signal("a", 5), Some(("a", 5)));
    assert!(!order.busy());
}

#[test]
fn a_signal_waits_for_the_work_ahead_of_it_and_not_for_later_work() {
    let mut order = Order::<&str>::default();
    let first = order.submit();
    assert_eq!(order.signal("frame", 10), None);
    let second = order.submit();
    assert_eq!(order.signal("frame", 11), None);
    // The second piece done is not known before the first: nothing fires
    // for a serial that is not ahead.
    assert!(order.complete(Serial(0)).is_empty());
    assert_eq!(order.complete(first), vec![("frame", 10)]);
    assert!(order.busy());
    assert_eq!(order.complete(second), vec![("frame", 11)]);
    assert!(!order.busy());
}

#[test]
fn signals_fire_in_the_order_made_even_when_completion_comes_in_one_step() {
    let mut order = Order::<u8>::default();
    order.submit();
    order.signal(1, 100);
    order.signal(2, 7);
    let last = order.submit();
    order.signal(1, 3);
    assert_eq!(order.complete(last), vec![(1, 100), (2, 7), (1, 3)]);
}

#[test]
fn a_signal_behind_a_waiting_signal_keeps_its_place() {
    let mut order = Order::<u8>::default();
    let work = order.submit();
    order.signal(1, 1);
    // Completion is not yet known to us; a second signal must not jump
    // ahead of the first.
    assert_eq!(order.signal(1, 2), None);
    assert_eq!(order.complete(work), vec![(1, 1), (1, 2)]);
}

#[test]
fn completion_never_runs_ahead_of_what_was_submitted() {
    let mut order = Order::<u8>::default();
    order.submit();
    order.complete(Serial(99));
    assert_eq!(order.completed(), Serial(1));
    order.submit();
    assert!(order.busy());
}

#[test]
fn nothing_is_reused_before_its_serial_completed() {
    let mut pool = Recycler::<&str>::default();
    pool.give_back(Serial(3), "allocator a");
    pool.give_back(Serial(5), "allocator b");
    assert_eq!(pool.take(Serial(2)), None);
    assert_eq!(pool.take(Serial(3)), Some("allocator a"));
    assert_eq!(pool.take(Serial(4)), None);
    assert_eq!(pool.retire(Serial(4)), 0);
    assert_eq!(pool.retire(Serial(5)), 1);
    assert_eq!(pool.resting(), 0);
}

fn new_fence(initial: u64) -> This {
    let mut out = std::ptr::null();
    assert_eq!(create(std::ptr::null(), initial, 2, &iid::FENCES[0], &mut out), S_OK);
    out
}

#[test]
fn the_title_reads_the_value_at_the_address_the_fence_gives() {
    let fence = new_fence(41);
    let address = slot::<extern "system" fn(This) -> u64>(fence, 0x60)(fence);
    // The value is the first field after the 16-byte header.
    assert_eq!(address, fence as u64 + 0x10);
    let read = || crate::memory::title::peek(address, true);
    assert_eq!(read(), Some(41));
    assert_eq!(slot::<extern "system" fn(This, u64) -> Hresult>(fence, 0x50)(fence, 7), S_OK);
    // Stored, not raised: 7 is below 41.
    assert_eq!(read(), Some(7));
    assert_eq!(slot::<extern "system" fn(This) -> u64>(fence, 0x40)(fence), 7);
    assert_eq!(slot::<extern "system" fn(This) -> u32>(fence, 0x58)(fence), 2);
    assert_eq!(slot::<extern "system" fn(This) -> u32>(fence, 0x10)(fence), 0);
}

#[test]
fn a_wait_already_met_is_answered_and_a_later_one_is_kept_until_the_value() {
    let fence = new_fence(0);
    let object = object::cast::<Fence>(fence).unwrap();
    assert!(object.on_completion(0, 1));
    assert!(!object.on_completion(4, 2));
    assert!(!object.on_completion(9, 3));
    object.store(5);
    let left: Vec<(u64, usize)> = object.waiters.lock().unwrap().clone();
    assert_eq!(left, vec![(9, 3)]);
    object::release::<Fence>(fence);
}

#[test]
fn a_held_fence_outlives_the_titles_release() {
    let fence = new_fence(0);
    let held = Held::of(fence).unwrap();
    assert_eq!(object::release::<Fence>(fence), 1);
    held.store(12);
    assert_eq!(held.completed(), 12);
    drop(held);
    assert!(Held::of(std::ptr::null()).is_none());
    assert!(object::Ref::<crate::queue::Queue>::of(std::ptr::null()).is_none());
}
