//! Review of d6f150e7: a blocking wait, past the time it says it is late.
use super::*;
use crate::object::slot;
use std::time::{Duration, Instant};

type Wait = extern "system" fn(This, u64, *mut c_void) -> HRESULT;
type Signal = extern "system" fn(This, u64) -> HRESULT;

/// Four threads block on values that come after 2.6 s (past the two seconds
/// after which what queues hold is run); one asks for a value there already
/// and one for an older one. All come back, none early, and an event set
/// beside them fires.
#[test]
fn blocked_threads_come_back_after_a_long_stall() {
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    let mut f = std::ptr::null();
    assert_eq!(create(std::ptr::null(), 5, 0, &FENCE_IIDS[0], &mut f), S_OK);
    let at = f as usize;
    let wait = slot::<Wait>(f, 0x48);
    for there in [0, 4, 5] {
        let now = Instant::now();
        assert_eq!(wait(f, there, std::ptr::null_mut()), S_OK);
        assert!(now.elapsed() < Duration::from_millis(500));
    }
    // SAFETY: a plain event.
    let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
    assert_eq!(wait(f, 8, event), S_OK);
    let start = Instant::now();
    let blocked: Vec<_> = (6..10u64)
        .map(|value| {
            std::thread::spawn(move || {
                let f = at as This;
                let r = slot::<Wait>(f, 0x48)(f, value, std::ptr::null_mut());
                (value, r, start.elapsed(), slot::<extern "system" fn(This) -> u64>(f, 0x40)(f))
            })
        })
        .collect();
    std::thread::sleep(Duration::from_millis(2600));
    for value in 6..10u64 {
        assert_eq!(slot::<Signal>(f, 0x50)(f, value), S_OK);
        std::thread::sleep(Duration::from_millis(60));
    }
    for b in blocked {
        let (value, r, took, now) = b.join().unwrap();
        assert_eq!(r, S_OK);
        assert!(now >= value, "woke at {now} for {value}");
        assert!(took >= Duration::from_millis(2600) && took < Duration::from_secs(10), "{value}: {took:?}");
    }
    // SAFETY: our event.
    assert_eq!(unsafe { WaitForSingleObject(event, 0) }, 0);
}
