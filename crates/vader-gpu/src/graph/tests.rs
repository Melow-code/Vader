use std::sync::{Arc, Mutex};

use super::*;
use crate::abi::iid;
use crate::abi::object::{self, This};
use crate::command::{Command, Recorder};
use crate::fence::Fence;

/// A card the test finishes by hand.
#[derive(Default)]
struct Hand {
    ran: Arc<Mutex<Vec<(Serial, usize)>>>,
    done: Arc<Mutex<u64>>,
}

impl Card for Hand {
    fn run(&mut self, serial: Serial, steps: Vec<Step>) {
        self.ran.lock().unwrap().push((serial, steps.len()));
    }
    fn completed(&mut self) -> Serial {
        Serial(*self.done.lock().unwrap())
    }
    fn wait(&mut self, serial: Serial) {
        let mut done = self.done.lock().unwrap();
        *done = (*done).max(serial.0);
    }
    fn present(&mut self, _: &Ref<Resource>, _: Option<&Ref<Resource>>, _: Serial) {}
}

fn fence() -> Held {
    let mut out: This = std::ptr::null();
    crate::fence::create(std::ptr::null(), 0, 0, &iid::FENCES[0], &mut out);
    let held = Held::of(out).unwrap();
    object::release::<Fence>(out);
    held
}

fn recording(commands: Vec<Command>) -> Recording {
    let mut list = Recorder::default();
    for command in commands {
        list.push(command).unwrap();
    }
    list.close().unwrap()
}

#[test]
fn a_signal_and_a_write_wait_for_the_card_and_come_in_that_order() {
    let _one = test_lock();
    let card = Hand::default();
    let (ran, done) = (card.ran.clone(), card.done.clone());
    test_reset(Some(Box::new(card)));
    let mut stamp = 0u64;
    let at = (&raw mut stamp) as u64;
    let frame = fence();
    let first = submit(&[recording(vec![Command::WriteValue { address: at, what: Written::Value(77), wide: true }])]);
    signal(frame.clone(), 1);
    let second = submit(&[recording(vec![])]);
    signal(frame.clone(), 2);
    assert_eq!((first, second), (Serial(1), Serial(2)));
    assert_eq!(ran.lock().unwrap().len(), 2);
    // The card has finished nothing: nothing is visible to the title.
    poll();
    assert_eq!((stamp, frame.completed()), (0, 0));
    *done.lock().unwrap() = 1;
    poll();
    assert_eq!((stamp, frame.completed()), (77, 1));
    // A blocking wait is carried by the card.
    block_until(|| frame.completed() >= 2);
    assert_eq!(frame.completed(), 2);
    assert_eq!(counts().submissions, 2);
    test_reset(None);
}

#[test]
fn without_a_card_work_completes_as_it_is_submitted() {
    let _one = test_lock();
    test_reset(None);
    let mut value = 0u32;
    let at = (&raw mut value) as u64;
    let frame = fence();
    signal(frame.clone(), 9);
    assert_eq!(frame.completed(), 9, "nothing ahead: stored at once");
    submit(&[recording(vec![Command::WriteValue { address: at, what: Written::Value(3), wide: false }])]);
    assert_eq!(value, 3);
    drain();
    test_reset(None);
}

#[test]
fn a_wait_for_a_value_nobody_wrote_is_counted_and_the_list_still_runs() {
    let _one = test_lock();
    test_reset(None);
    let value = 1u64;
    let at = (&raw const value) as u64;
    let met = Command::WaitValue { address: at, comparison: 7, reference: 1, wide: true };
    let unmet = Command::WaitValue { address: at, comparison: 7, reference: 2, wide: true };
    submit(&[recording(vec![met])]);
    assert_eq!(counts().waits_unmet, 0);
    submit(&[recording(vec![unmet])]);
    assert_eq!(counts().waits_unmet, 1);
    assert_eq!(counts().recordings, 2);
    test_reset(None);
}

#[test]
fn what_a_list_was_handed_is_freed_behind_the_work_that_may_name_it() {
    let _one = test_lock();
    let card = Hand::default();
    let done = card.done.clone();
    test_reset(Some(Box::new(card)));
    struct Flag(Arc<Mutex<bool>>);
    impl Drop for Flag {
        fn drop(&mut self) {
            *self.0.lock().unwrap() = true;
        }
    }
    let freed = Arc::new(Mutex::new(false));
    submit(&[recording(vec![])]);
    retire(Box::new(Flag(freed.clone())));
    assert!(!*freed.lock().unwrap(), "the submission is in flight");
    *done.lock().unwrap() = 1;
    retire(Box::new(()));
    assert!(*freed.lock().unwrap());
    test_reset(None);
}
