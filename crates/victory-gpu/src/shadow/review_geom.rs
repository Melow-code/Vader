//! Review of b450ae1d and 6231fc2a: the windows behind views with no length.
use super::*;

/// The names asks get, for every grid and reach: an ask lies in its window,
/// an unsized one reads `reach` on, and at reach 0 all is as it was.
#[test]
fn every_ask_lies_in_the_window_it_names() {
    let mut seed = 3u64;
    let mut next = |n: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 30) % n
    };
    for _ in 0..200_000 {
        let reach = reach_of(Some(next(65) * 64));
        let g = [64u64 << 10, 256 << 10, 1 << 20, WINDOW][next(4) as usize];
        let address = 0x1_0000_0000 + next(64 << 20);
        let most = [16, 64 << 10, 4 << 20, 9 << 20][next(4) as usize];
        let len = 2 + next(most);
        let (start, bytes) = named_window(address, address + len, false, g, reach);
        assert!(start <= address && start + bytes >= address + len);
        let (start, bytes) = named_window(address, address + 1, true, g, reach);
        assert!(start <= address && start + bytes >= address + reach);
        assert_eq!(start % WINDOW, 0);
        // Off: the old names, to the byte.
        assert_eq!(named_window(address, address + len, false, g, 0), window_of(address, address + len, g));
        assert_eq!(named_window(address, address + 1, true, g, 0), window_of(address, address + 1, WINDOW));
        // A tail ends where its cell's long window does.
        let (from, tail) = tail_of(address, address + 1, reach);
        assert!(from <= address);
        assert_eq!(from + tail, start + WINDOW + reach);
    }
}

/// On the card: an unsized ask 4 KiB below a 4 MiB line, and a sized ask in
/// the cell, get one copy; it holds a block that runs over the line, whose
/// far half the title then writes again.
#[test]
fn a_block_over_the_line_is_in_one_copy() {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
    if host().is_none() {
        eprintln!("no host GPU; skipped");
        return;
    }
    // SAFETY: memory of our own that stays.
    let at = unsafe { VirtualAlloc(std::ptr::null(), 16 << 20, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as u64;
    assert_ne!(at, 0);
    let line = at.next_multiple_of(WINDOW) + WINDOW;
    let ask = line - 4096;
    let block = 1_100_000usize;
    // SAFETY: inside the memory above (line + 4 MiB at the most).
    unsafe { std::ptr::write_bytes(ask as *mut u8, 0x11, block) };
    let unsized_copy = find(ask, 1).expect("a window");
    assert!(unsized_copy.left(ask) >= block as u64, "the block is cut off after {} bytes", unsized_copy.left(ask));
    let sized_copy = find(line - 8192, 64).expect("a window");
    assert!(Arc::ptr_eq(&unsized_copy, &sized_copy), "one cell, two copies");
    let other = find(line + 100, 64).expect("a window");
    assert!(!Arc::ptr_eq(&unsized_copy, &other));
    let host = host().unwrap();
    let mut seen = Vec::new();
    for value in [0x11u8, 0x77] {
        // SAFETY: as above.
        unsafe { std::ptr::write_bytes(line as *mut u8, value, block - 4096) };
        let list = host.new_list().unwrap();
        unsized_copy.refresh(&list, ask, unsized_copy.left(ask));
        list.close();
        host.execute(&[&list]);
        // (The copy's CPU side: with no card side this is what shaders see.)
        if unsized_copy.card.is_none() {
            let to = (line - unsized_copy.start) as usize + 1_000_000;
            // SAFETY: inside the copy's mapping.
            seen.push(unsafe { unsized_copy.data.add(to).read_volatile() });
            assert_eq!(seen.last(), Some(&value));
        }
    }
    eprintln!("read past the line: {seen:x?}");
}

/// What is taken out when title memory is remapped reaches windows that
/// begin a whole cell and the reach below.
#[test]
fn a_window_is_looked_for_as_far_below_as_it_reaches() {
    let at = 0x2_0000_0000u64 + WINDOW + reach() - 1;
    let key = unsized_window(0x2_0000_0000, reach());
    let range = (at.saturating_sub(WINDOW + reach()), 0)..(at + 1, 0);
    assert!(range.contains(&key) && key.0 + key.1 > at);
}
