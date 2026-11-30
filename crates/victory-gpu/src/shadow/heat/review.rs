//! Review of 7a7200d4e: what the moves do to windows nobody asks for, to
//! those shaders may write without a word, and when a copy cannot be made.
use super::tests::{ALONE, ON};
use super::*;
use crate::shadow::{Arena, Card, LOOSE, WINDOW, WINDOW_CARD_BYTES, carded, find};
use std::sync::atomic::Ordering;

/// Memory of our own that stays, and an ask in it on a window's line.
fn title(bytes: usize) -> u64 {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
    // SAFETY: as above.
    let at = unsafe { VirtualAlloc(std::ptr::null(), bytes, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as u64;
    assert_ne!(at, 0);
    at.next_multiple_of(WINDOW)
}

/// A window's copy as `loose` makes it, on the card or not.
fn window(start: u64, len: u64, card: bool) -> Arc<Shadow> {
    let host = crate::host::host().unwrap();
    let (staging, data) = host.shared_buffer(len).unwrap();
    let (buffer, card) = if card {
        WINDOW_CARD_BYTES.fetch_add(len, Ordering::Relaxed);
        let card = Card {
            staging: crate::shadow::CardCpu::Shared(staging),
            before: OnceLock::new(),
            before_lock: Mutex::new(()),
            dirty: Mutex::default(),
            sent: Mutex::default(),
            touched: Default::default(),
            me: OnceLock::new(),
            size: len,
            arena: Arena::No,
        };
        (host.uav_buffer(len).unwrap(), Some(card))
    } else {
        (staging, None)
    };
    // SAFETY: a live buffer.
    let gpu = unsafe { buffer.GetGPUVirtualAddress() };
    let mut shadow = Shadow::new(buffer, data, gpu, start, len);
    shadow.window = true;
    shadow.card = card;
    let shadow = Arc::new(shadow);
    carded(&shadow);
    shadow
}

/// [`ON`] for as long as it lives.
struct On(bool);

impl On {
    fn new() -> On {
        ON.store(true, Relaxed);
        On(FULL.swap(false, Relaxed))
    }
}

impl Drop for On {
    fn drop(&mut self) {
        ON.store(false, Relaxed);
        FULL.store(self.0, Relaxed);
        *DUE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

fn ready() -> bool {
    crate::host::host().is_some_and(|h| h.card_ready())
}

/// The coldest windows of all are those nobody asks for any more, and no ask
/// comes to make them on the other side: they stood between the table and
/// what is due, where no idle sweep sees them, kept their room on the card
/// for good, and nothing hot got any.
#[test]
fn a_window_nobody_asks_for_gives_its_room() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    if !ready() {
        return;
    }
    let _on = On::new();
    let at = title(32 << 20);
    let (idle, hot) = ((at, WINDOW), (at + WINDOW, WINDOW));
    let mut map = BTreeMap::new();
    map.insert(idle, window(idle.0, idle.1, true));
    map.insert(hot, window(hot.0, hot.1, false));
    let there = Arc::downgrade(&map[&idle]);
    let mut due = false;
    for _ in 0..8 {
        crate::frame::test_advance();
        crate::frame::test_advance();
        std::thread::sleep(std::time::Duration::from_millis(400));
        if let Some(hot) = map.get(&hot) {
            for _ in 0..1000 {
                hot.heat.asked();
            }
        }
        let bytes = if there.strong_count() > 0 { WINDOW } else { 0 };
        for gone in look(&mut map, WINDOW, bytes) {
            drop(gone);
        }
        due |= DUE.lock().unwrap().as_ref().and_then(|d| d.get(&hot)).is_some_and(|d| d.0);
    }
    assert_eq!(there.strong_count(), 0, "its room on the card was never given");
    assert!(due, "the hot window did not get it");
}

/// A window a slot shows gives nothing of the card's memory back when it is
/// replaced: it does not leave the card.
#[test]
fn a_window_a_slot_shows_does_not_leave_the_card() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    if !ready() {
        return;
    }
    let _on = On::new();
    let at = title(32 << 20);
    let (shown, hot) = ((at, WINDOW), (at + WINDOW, WINDOW));
    let mut map = BTreeMap::new();
    map.insert(shown, window(shown.0, shown.1, true));
    map.insert(hot, window(hot.0, hot.1, false));
    let slot = map[&shown].buffer.clone();
    for _ in 0..3 {
        if let Some(s) = map.get(&shown) {
            s.heat.asked();
        }
        if let Some(hot) = map.get(&hot) {
            for _ in 0..1000 {
                hot.heat.asked();
            }
        }
        look(&mut map, WINDOW, WINDOW);
        assert!(map.contains_key(&shown), "made again in the PC's memory, with its card side kept by the slot");
    }
    drop(slot);
}

/// Windows the CPU fills through the bus (`VICTORY_WINDOWS_BAR_MB`) have a
/// room of their own: they take none of the other's, so nothing is sent off
/// the card for a place that is being given already.
#[test]
fn mapped_windows_take_no_room_of_the_others() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    if !ready() {
        return;
    }
    let _on = On::new();
    let at = title(32 << 20);
    let [cold, mapped, hot] = [0, 1, 2].map(|n| (at + n * WINDOW, WINDOW));
    let mut map = BTreeMap::new();
    map.insert(cold, window(cold.0, cold.1, true));
    map.insert(hot, window(hot.0, hot.1, false));
    let bar = Arc::into_inner(window(mapped.0, mapped.1, false)).map(|mut s| {
        s.mapped = true;
        crate::shadow::WINDOW_MAPPED_BYTES.fetch_add(WINDOW, Ordering::Relaxed);
        Arc::new(s)
    });
    map.insert(mapped, bar.unwrap());
    map[&cold].heat.asked();
    for _ in 0..1000 {
        map[&hot].heat.asked();
    }
    // Room for two: one has it, one's memory is on its way out.
    look(&mut map, 2 * WINDOW, 2 * WINDOW);
    assert!(map.contains_key(&cold), "sent off the card for a place that is coming");
}

/// A window that is asked for no more does not move at all, on whichever side.
#[test]
fn a_window_once_asked_for_stays_where_it_is() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    if !ready() {
        return;
    }
    let _on = On::new();
    let at = title(32 << 20);
    let key = (at, WINDOW);
    let mut map = BTreeMap::new();
    map.insert(key, window(key.0, key.1, false));
    FULL.store(true, Relaxed);
    map[&key].heat.asked();
    // (Asked for this second: it may go there.)
    look(&mut map, 4 * WINDOW, 0);
    look(&mut map, 4 * WINDOW, 0);
    for _ in 0..8 {
        look(&mut map, 4 * WINDOW, 0);
        assert!(map.contains_key(&key), "due on the card although nobody asks: no idle sweep sees it");
    }
}

/// A copy that cannot be made: the one that was there is not lost (slots and
/// lists may show it), it is put back by the next look.
#[test]
fn a_copy_that_cannot_be_made_leaves_the_old_one() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    if !ready() {
        return;
    }
    let _on = On::new();
    let at = title(32 << 20);
    let key = (at, WINDOW);
    let old = window(key.0, key.1, false);
    DUE.lock().unwrap().get_or_insert_with(HashMap::new).insert(key, (true, old.clone()));
    // (`loose` returns where no buffer could be made.)
    drop(Making::of(key));
    let mut map = BTreeMap::new();
    look(&mut map, 0, 0);
    assert!(map.get(&key).is_some_and(|s| Arc::ptr_eq(s, &old)), "the window's copy was dropped");
}

/// Shaders write a window through a view they pick from the heap: nobody
/// declares it (`crate::picked`), and what they wrote is in that copy alone.
#[test]
fn a_window_with_an_unordered_view_does_not_move() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    if !ready() {
        return;
    }
    let at = title(16 << 20);
    let shadow = find(at, 4096).expect("a window");
    assert!(free(&shadow, false));
    assert!(crate::descriptor::host::review_unordered_view(at, 4096), "a view");
    assert!(!free(&shadow, false), "it moves, and what shaders wrote is not in the new copy");
}

/// On the card: what shaders write into the copy a slot shows (the list
/// declares it of the new one) comes into title memory and the new copy; and
/// what the title writes then goes to both.
#[test]
fn what_is_written_in_the_old_copy_comes_to_the_new_one() {
    use windows::Win32::Graphics::Direct3D12::*;
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    if !ready() {
        return;
    }
    let host = crate::host::host().unwrap();
    let read = |buffer: &ID3D12Resource, offset: u64| -> u32 {
        let (back, data) = host.shared_buffer(65536).unwrap();
        let list = host.new_list().unwrap();
        // SAFETY: an open list, live buffers.
        unsafe { list.list.CopyBufferRegion(&back, 0, buffer, offset, 4) };
        list.keep(&back);
        list.keep(buffer);
        list.close();
        host.execute(&[&list]);
        // SAFETY: the mapping.
        unsafe { data.cast::<u32>().read_volatile() }
    };
    for (old_on_card, n) in [(false, 1u32), (true, 2)] {
        let at = title(16 << 20);
        let ask = at + 8192;
        let key = {
            let s = find(ask, 256).expect("a window");
            (s.start, s.len)
        };
        let old = window(key.0, key.1, old_on_card);
        LOOSE.write().unwrap().remove(&key);
        // SAFETY: the memory above.
        unsafe { std::ptr::write_bytes(ask as *mut u8, 0x11, 256) };
        let list = host.new_list().unwrap();
        old.refresh(&list, ask, 256);
        list.close();
        host.execute(&[&list]);
        assert_eq!(read(&old.buffer, ask - key.0), 0x1111_1111);
        let slot = old.buffer.clone();
        DUE.lock().unwrap().get_or_insert_with(HashMap::new).insert(key, (false, old.clone()));
        ON.store(true, Relaxed);
        let new = find(ask, 256).expect("a window");
        ON.store(false, Relaxed);
        assert!(new.heat.older().is_some_and(|o| Arc::ptr_eq(&o, &old)));
        // A list whose shaders write through the slot; it knows the new copy.
        let (up, data) = host.upload_buffer(65536).unwrap();
        let value = 0x5a5a_0000 | n;
        // SAFETY: the mapping.
        unsafe { data.cast::<u32>().write(value) };
        let list = host.new_list().unwrap();
        new.refresh(&list, ask, 256);
        new.gpu_writes(&list, ask, 256);
        // SAFETY: an open list, live buffers.
        unsafe { list.list.CopyBufferRegion(&slot, ask - key.0 + 16, &up, 0, 4) };
        list.keep(&up);
        list.close();
        host.execute(&[&list]);
        // SAFETY: the memory above.
        let landed = unsafe { ((ask + 16) as *const u32).read_volatile() };
        assert_eq!(landed, value, "what shaders wrote through the slot did not come back (old on the card: {old_on_card})");
        // The next list that reads: both copies have it, and the title's next write.
        // SAFETY: the memory above.
        unsafe { ((ask + 32) as *mut u32).write_volatile(!value) };
        let list = host.new_list().unwrap();
        new.refresh(&list, ask, 256);
        list.close();
        host.execute(&[&list]);
        for copy in [&old, &new] {
            assert_eq!(read(&copy.buffer, ask - key.0 + 16), value);
            assert_eq!(read(&copy.buffer, ask - key.0 + 32), !value);
            assert_eq!(read(&copy.buffer, ask - key.0), 0x1111_1111);
        }
        drop(slot);
    }
}
