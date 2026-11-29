//! A blocking wait that nothing meets.
use super::*;
use crate::object::slot;
use std::time::{Duration, Instant};

/// Late once every two seconds, the first time told apart, and never twice for
/// the same two seconds.
#[test]
fn a_wait_is_late_again_every_two_seconds() {
    let mut late = Late::default();
    let at = |ms| Duration::from_millis(ms);
    assert_eq!(late.due(at(0)), None);
    assert_eq!(late.due(at(1999)), None);
    assert_eq!(late.due(at(2000)), Some(true));
    assert_eq!(late.due(at(3999)), None);
    assert_eq!(late.due(at(4010)), Some(false));
    assert_eq!(late.due(at(4020)), None);
    // A sleep over several of them is one look; and the first may be late.
    assert_eq!(late.due(at(11_000)), Some(false));
    assert_eq!(late.due(at(11_500)), None);
    assert_eq!(late.due(at(12_000)), Some(false));
    assert_eq!(Late::default().due(at(60_000)), Some(true));
}

#[test]
#[ignore = "run by its parent, in a process of its own: it loses the card"]
fn lost_card_child() {
    use windows::Win32::Graphics::Direct3D12::ID3D12Device5;
    use windows::core::Interface;
    let Some(host) = crate::host::host() else {
        println!("no host GPU");
        return;
    };
    let device: ID3D12Device5 = host.device.cast().expect("a device that can be removed");
    // SAFETY: a live device; what it loses is this process's own.
    unsafe { device.RemoveDevice() };
    let mut f = std::ptr::null();
    assert_eq!(create(std::ptr::null(), 0, 0, &FENCE_IIDS[0], &mut f), S_OK);
    println!("waiting");
    slot::<extern "system" fn(This, u64, *mut c_void) -> HRESULT>(f, 0x48)(f, 1, std::ptr::null_mut());
    println!("came back");
}

/// With the card lost a blocking wait ends the run and says why; it does not
/// go on for ever.
#[test]
fn a_wait_ends_when_the_card_is_lost() {
    let mut run = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "fence::late_tests::lost_card_child", "--ignored", "--nocapture"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // (It ends by an abort, which Windows reports on first: the half minute
    // there was did not do on a busy VM, with the failure said long before.)
    let started = Instant::now();
    while run.try_wait().unwrap().is_none() && started.elapsed() < Duration::from_secs(180) {
        std::thread::sleep(Duration::from_millis(100));
    }
    let ended = run.try_wait().unwrap().is_some();
    if !ended {
        run.kill().unwrap();
    }
    let out = run.wait_with_output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if text.contains("no host GPU") {
        eprintln!("no host GPU; skipped");
        return;
    }
    assert!(text.contains("waiting"), "{text}");
    assert!(ended, "the wait goes on although nothing can meet it:\n{text}");
    assert!(!out.status.success() && text.contains("cannot end"), "{text}");
}
