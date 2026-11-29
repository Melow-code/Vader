//! Review of 411b5262 and e0275d48: how long a frame can stand still. The
//! counter is the process's own, so each check runs in a process of its own.
use super::*;

fn child(name: &str) -> (bool, String) {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("pipeline::make::review_geom::{name}"), "--ignored", "--nocapture"])
        .output()
        .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(text.contains("1 passed") || text.contains("1 failed"), "the child ran no test:\n{text}");
    (out.status.success(), text)
}

#[test]
#[ignore = "run by its parent, in a process of its own"]
fn most_child() {
    let most = compute_waits_most();
    let mut waited = Duration::ZERO;
    let one = most / 10;
    while compute_room(7) {
        compute_spent(7, one);
        waited += one;
        assert!(waited <= most + one);
    }
    assert_eq!(waited, most);
    assert!(compute_room(8), "the next frame starts anew");
    compute_spent(8, most * 3);
    assert!(!compute_room(8));
}

#[test]
#[ignore = "run by its parent, in a process of its own"]
fn late_child() {
    let most = compute_waits_most();
    compute_spent(7, most);
    assert!(!compute_room(7));
    // A thread whose wait began in the frame before comes back.
    compute_spent(6, Duration::from_millis(1));
    assert!(!compute_room(7), "the frame has waited {most:?} and waits again");
}

/// A frame's dispatches stop waiting for their own pipelines once it has
/// waited its most; the next frame starts anew.
#[test]
fn a_frame_waits_its_most_and_no_more() {
    let (ok, text) = child("most_child");
    assert!(ok, "{text}");
}

/// A thread that began its wait in the frame before and ends it in this one
/// does not give this frame its time back.
#[test]
fn a_wait_that_began_a_frame_ago_gives_no_time_back() {
    let (ok, text) = child("late_child");
    assert!(ok, "{text}");
}

/// A pipeline several threads ask for at once is built once, and all of them
/// come back with it.
#[test]
fn threads_that_wait_for_one_pipeline_build_it_once() {
    let p = Arc::new(Pending::new(Vec::new(), None));
    let built = Arc::new(AtomicU64::new(0));
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let (p, built) = (p.clone(), built.clone());
            std::thread::spawn(move || {
                p.make_with(|| {
                    built.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(50));
                    None
                });
                p.made.get().is_some()
            })
        })
        .collect();
    assert!(threads.into_iter().all(|t| t.join().unwrap()));
    assert_eq!(built.load(Ordering::SeqCst), 1);
}

/// A build that panics leaves no one waiting.
#[test]
fn a_build_that_panics_lets_its_waiters_go() {
    let p = Pending::new(Vec::new(), None);
    p.make_with(|| panic!("on purpose"));
    assert!(matches!(p.made.get(), Some(None)));
}

/// A compute pipeline that takes longer than the frame may wait: the dispatch
/// comes back without it in that time, whoever makes it, and the next one of
/// the frame does not wait. (Run of 2026-11-29: the driver took more than 30 s
/// over one, and the title's watchdog ended the game.)
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn stuck_child() {
    assert_eq!(compute_waits_most(), Duration::from_millis(300), "asked for by the parent");
    let new = || Arc::new(Pending::new(Vec::new(), None));
    let (stuck, after) = (new(), new());
    assert!(QUEUE.lock().unwrap().claim(&stuck));
    let maker = stuck.clone();
    let (begun, wait_begun) = std::sync::mpsc::channel();
    let making = std::thread::spawn(move || {
        maker.make_with(|| {
            begun.send(()).unwrap();
            std::thread::sleep(Duration::from_secs(5));
            None
        });
    });
    wait_begun.recv().unwrap();
    let began = Instant::now();
    assert!(ready(&stuck).is_none());
    let took = began.elapsed();
    assert!(took >= Duration::from_millis(290) && took < Duration::from_secs(3), "{took:?}");
    assert!(stuck.made.get().is_none());
    assert!(!compute_room(crate::frame::current()));
    making.join().unwrap();
    assert!(stuck.made.get().is_some());
    // The next frame waits again, for one made at once beside it.
    crate::frame::test_advance();
    let began = Instant::now();
    let _ = ready(&after);
    assert!(after.made.get().is_some() && began.elapsed() < Duration::from_millis(290));
}

#[test]
fn a_frame_is_not_held_by_one_pipeline() {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "pipeline::make::review_geom::stuck_child", "--ignored", "--nocapture"])
        .env("VICTORY_PIPELINE_COMPUTE_WAIT_MS", "300")
        .output()
        .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success() && text.contains("1 passed"), "{text}");
}

/// One taken to be made beside is no worker's any more, whatever list it was
/// in, and one a worker has is not taken.
#[test]
fn a_pipeline_is_claimed_once() {
    let new = || Arc::new(Pending::new(Vec::new(), None));
    let (fresh, early, asked, promoted, other) = (new(), new(), new(), new(), new());
    let mut queue = Queue::new();
    WAITING.fetch_add(8, Ordering::Relaxed); // (claims count down)
    queue.push_as(&early, EARLY, true);
    queue.push_as(&asked, REQUESTED, false);
    queue.push_as(&promoted, EARLY, false);
    queue.push_as(&promoted, REQUESTED, false);
    queue.push_as(&other, REQUESTED, false);
    for p in [&fresh, &early, &asked, &promoted] {
        assert!(queue.claim(p));
        assert!(!queue.claim(p));
        assert_eq!(queue.push_as(p, REQUESTED, false), None);
    }
    assert!(Arc::ptr_eq(&queue.pop(false, 4).unwrap(), &other));
    assert!(!queue.claim(&other), "a worker's");
    assert!(queue.pop(false, 4).is_none());
    assert_eq!(queue.slow_now, 0);
    WAITING.fetch_sub(8 - 3, Ordering::Relaxed);
}

/// The waits of a title frame that brings no present end well before its
/// 30 s watchdog, however many of them have a budget of their own left.
#[test]
fn waits_end_when_nothing_was_presented_for_long() {
    let limit = Duration::from_secs(15);
    assert_eq!(held_left(limit, 0, 1_000_000), Duration::MAX, "nothing presented yet");
    assert_eq!(held_left(limit, 5_001, 5_000), limit);
    assert_eq!(held_left(limit, 5_001, 19_000), Duration::from_secs(1));
    assert_eq!(held_left(limit, 5_001, 20_000), Duration::ZERO);
    assert_eq!(held_left(limit, 5_001, 900_000), Duration::ZERO);
    assert_eq!(held_left(Duration::MAX, 5_001, 900_000), Duration::MAX - Duration::from_millis(895_000));
    assert_eq!(held_left(limit, 9_001, 3_000), limit, "a present meanwhile");
}
