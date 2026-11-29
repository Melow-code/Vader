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
#[ignore = "finding (minor): COMPUTE_SPENT starts over for an older frame"]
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
