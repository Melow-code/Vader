//! Review of 025609bc: every mesh record keeps exactly what the console
//! gives (X alone), by both clamps, at the edges and with a count buffer.
use super::*;

const MESH: u32 = 10;

fn run(warp: &mut WarpHarness, records: &[[u32; 4]], count: Option<u32>, ahead: bool) -> (Vec<[u32; 4]>, u32) {
    let bytes = records.len() * 16;
    let (src, src_at, _) = warp.shared_buffer(bytes as u64);
    let (budget, budget_at, budget_gpu) = warp.shared_buffer(256);
    let (back, back_at, _) = warp.shared_buffer(bytes as u64);
    let (counter, counter_at, _) = warp.shared_buffer(256);
    let dst = warp.default_uav(bytes as u64);
    // SAFETY: mapped buffers of these sizes, nothing runs.
    unsafe {
        std::ptr::copy_nonoverlapping(records.as_ptr().cast(), src_at, bytes);
        std::ptr::write_bytes(budget_at, 0, 256);
        counter_at.cast::<u32>().write_volatile(count.unwrap_or(0));
    }
    assert!(record_clamp_as(
        &warp.clamp,
        &warp.list,
        (&dst, D3D12_RESOURCE_STATE_COMMON),
        budget_gpu,
        (&src, 0),
        count.map(|_| (&counter, 0)),
        (MESH, 16, records.len() as u32),
        ahead,
    ));
    // SAFETY: an open list and live buffers.
    unsafe {
        warp.list.ResourceBarrier(&[transition(
            &dst,
            D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        warp.list.CopyBufferRegion(&back, 0, &dst, 0, bytes as u64);
    }
    warp.submit_and_wait();
    drop(budget);
    // SAFETY: the work is done; mapped buffers.
    unsafe {
        (
            std::slice::from_raw_parts(back_at.cast::<[u32; 4]>().cast_const(), records.len()).to_vec(),
            budget_at.cast::<u32>().read_volatile(),
        )
    }
}

fn want(x: u32, rest: u32) -> [u32; 4] {
    if x <= 65_535 { [x, 1, 1, rest] } else { [0, 0, 0, rest] }
}

fn all(mut warp: WarpHarness) {
    // Y and Z are whatever memory held: nothing of them may reach the host.
    let xs = [1u32, 2, 31, 128, 65_534, 65_535, 65_536, 65_537, 1 << 24, u32::MAX, 0];
    let junk = [0u32, 1, 2, 65_535, 65_536, u32::MAX];
    let mut records = Vec::new();
    for x in xs {
        for (i, y) in junk.into_iter().enumerate() {
            records.push([x, y, junk[(i * 5 + 2) % junk.len()], 0xC0DE_0000 + records.len() as u32]);
        }
    }
    // A group of 64 at a time, so that the budget holds what is asked.
    for part in records.chunks(64) {
        for ahead in [false, true] {
            let (out, spent) = run(&mut warp, part, None, ahead);
            let mut left = 1u64 << 27;
            for (got, asked) in out.iter().zip(part) {
                let cost = u64::from(if asked[0] <= 65_535 { asked[0] } else { 0 }) * 128;
                assert!(cost <= left, "the test itself must stay inside the budget");
                left -= cost;
                assert_eq!(*got, want(asked[0], asked[3]), "{asked:x?} ahead {ahead}");
            }
            assert_eq!(u64::from(spent), (1u64 << 27) - left, "ahead {ahead}");
        }
    }
    // The console's record is one word: X at the very end of a buffer is
    // read and what lies past the count is not run.
    let few: Vec<[u32; 4]> = (0..8).map(|i| [10 + i, 0, 0, 7]).collect();
    let (out, spent) = run(&mut warp, &few, Some(3), false);
    for (i, got) in out.iter().enumerate().take(3) {
        assert_eq!(*got, [10 + i as u32, 1, 1, 7]);
    }
    assert_eq!(spent, (10 + 11 + 12) * 128, "records past the count charge nothing");
    // The budget: 16 x 65,535 groups fit, the seventeenth does not and runs
    // empty in all three words.
    let many: Vec<[u32; 4]> = (0..18).map(|_| [65_535, 0, 0, 9]).collect();
    let (out, spent) = run(&mut warp, &many, None, false);
    assert!(spent <= 1 << 27);
    let ran = out.iter().filter(|r| r[..3] == [65_535, 1, 1]).count();
    assert_eq!(ran, 16);
    assert!(out[16..].iter().all(|r| r[..3] == [0, 0, 0] && r[3] == 9));
}

#[test]
fn mesh_records_take_x_alone_on_warp() {
    if let Some(warp) = WarpHarness::new() {
        all(warp);
    }
}

#[test]
fn mesh_records_take_x_alone_on_the_card() {
    match WarpHarness::on(false) {
        Some(card) => all(card),
        None => eprintln!("no card; skipped"),
    }
}
