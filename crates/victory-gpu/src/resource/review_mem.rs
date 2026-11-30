//! Review of work/neo-memory, the whole turn on the card: textures the title
//! placed and shows through heap slots are uploaded by the pass, read through
//! some of the slots, let go by slot eviction and parked, written again,
//! recycled, read, and back.
use super::*;
use crate::descriptor;
use crate::feedback::review_mem::{SWITCHES, alive, child, copies_landed, here, parked_now, read_through};
use crate::object::slot;

/// 256x256 BC7, nine levels: some 90 KiB, so the fingerprint leaves some out.
const TEXTURE: [u32; 14] = [3, 0, 0, 0, 256, 0, 256, 0x9_0001, 98, 1, 0, 0x105, 0, 0];

struct Texture {
    at: *mut u8,
    bytes: usize,
}

impl Texture {
    fn new(seed: usize) -> Texture {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        let bytes = placed_bytes(&TEXTURE).unwrap() as usize;
        assert!(bytes > 80 << 10, "{bytes}");
        // SAFETY: memory of our own that stays.
        let at = unsafe { VirtualAlloc(std::ptr::null(), bytes, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) }.cast::<u8>();
        let t = Texture { at, bytes };
        t.fill(0, bytes, seed);
        t
    }

    fn fill(&self, from: usize, bytes: usize, seed: usize) {
        assert!(from + bytes <= self.bytes);
        // SAFETY: the memory above.
        unsafe { (from..from + bytes).for_each(|i| self.at.add(i).write((i * 13 + i / 509 + seed * 7) as u8)) }
    }

    fn this(&self) -> This {
        texture_at(self.at as u64, &TEXTURE).unwrap()
    }

    /// Whether the card's copy of level 0 is what title memory holds now.
    fn on_the_card(&self) -> bool {
        use windows::Win32::Graphics::Direct3D12::*;
        let host = crate::host::host().unwrap();
        let copy = host_copy(self.this()).unwrap();
        assert_eq!(copy.base, 0);
        let layout = texture_memory(self.this()).and_then(|(_, d)| texture_layout(&d).map(|t| t.planes[0].layout.clone())).unwrap();
        let (pitch, rows) = (1024usize, 64usize);
        let mut expected = vec![0u8; pitch * rows];
        // SAFETY: the memory above.
        let tiled = unsafe { std::slice::from_raw_parts(self.at, self.bytes) };
        layout.detile(tiled, 0, 0, &mut expected, pitch, pitch * rows).unwrap();
        let back = host.read_back_buffer((pitch * rows) as u64).unwrap();
        let list = host.new_list().unwrap();
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(&back) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT(98),
                        Width: 256,
                        Height: 256,
                        Depth: 1,
                        RowPitch: pitch as u32,
                    },
                },
            },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(&copy.texture) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let source = D3D12_RESOURCE_STATE_COPY_SOURCE;
        // SAFETY: an open list, live resources; the mapping spans the buffer.
        unsafe {
            let state = D3D12_RESOURCE_STATES(copy.state.load(std::sync::atomic::Ordering::Relaxed) as i32);
            if state != source && state.0 != 0 {
                list.list.ResourceBarrier(&[crate::host::transition(&copy.texture, state, source)]);
            }
            list.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            if state != source && state.0 != 0 {
                list.list.ResourceBarrier(&[crate::host::transition(&copy.texture, source, state)]);
            }
            list.close();
            host.execute(&[&list]);
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data)).unwrap();
            let same = std::slice::from_raw_parts(data.cast::<u8>(), pitch * rows) == expected.as_slice();
            back.Unmap(0, None);
            same
        }
    }

    fn has_copy(&self) -> bool {
        copy_state(self.this()).unwrap().0 == 2
    }
}

struct Rig {
    heaps: Vec<This>,
    /// The slots shaders read in each frame, of the first heap.
    read: Vec<u32>,
    bake: bool,
}

impl Rig {
    fn heap(&mut self) -> This {
        let mut out = std::ptr::null();
        // Views, 32 of them, shader visible; not placed.
        let words = [0u32, 32, 1, 0, 0, 0, 0, 0];
        let iid = object::guid(0x8efb471d, 0x616c, 0x4f49, [0x90, 0xf7, 0x12, 0x7b, 0xb7, 0x63, 0xfa, 0x51]);
        assert_eq!(descriptor::create_heap(std::ptr::null(), words.as_ptr().cast(), &iid, &mut out), S_OK);
        assert!(descriptor::heap(out).host().is_some());
        self.heaps.push(out);
        out
    }

    /// The title writes a view of `t` from level `first` into slot `index`.
    fn write(&self, heap: This, index: u32, t: &Texture, first: u32) {
        let at = t.at as u64;
        let mut view = [0u32; 16];
        (view[0], view[1], view[2]) = (98, 4, 0x1688);
        (view[4], view[5]) = (first, 9 - first);
        (view[10], view[11]) = (at as u32, (at >> 32) as u32);
        let handle = descriptor::heap(heap).handle(index).unwrap();
        descriptor::create_placed_srv(std::ptr::null(), &TEXTURE, &view, handle);
    }

    /// A frame: the passes, and what the shaders read.
    fn frame(&self) {
        let host = crate::host::host().unwrap();
        crate::frame::test_advance();
        let list = host.new_list().unwrap();
        for &heap in &self.heaps {
            crate::draw::review_mem::pass(&list, heap, self.bake);
        }
        read_through(&list, &descriptor::heap(self.heaps[0]).host().unwrap().heap, &self.read);
        list.close();
        host.execute(&[&list]);
        std::thread::sleep(std::time::Duration::from_millis(4));
    }

    fn frames(&self, n: usize) {
        (0..n).for_each(|_| self.frame());
    }

    fn shows(&self, heap: This, index: u32) -> bool {
        let heap = descriptor::heap(heap);
        let host = heap.host().unwrap();
        host.made(index) && host.texture_slot_made_from(index, heap.handle(index).unwrap())
    }

    /// Frames until `done`; panics after `most` that took 20 seconds (what
    /// other threads do beside the frames is late on a busy PC).
    fn until(&self, what: &str, most: usize, done: impl Fn() -> bool) -> usize {
        let began = std::time::Instant::now();
        let mut n = 0;
        while !done() {
            assert!(n < most || began.elapsed().as_secs() < 20, "{what}: not after {n} frames");
            self.frame();
            n += 1;
        }
        n
    }

    /// Slot eviction under pressure, or (`false`) with the card empty.
    fn evict(&self, pressed: bool) {
        let used = if pressed { 99 << 30 } else { 1 << 30 };
        slot_evict(Some([100 << 30, used, 0, 0]), 1000, 2, 0);
    }

    /// Past the idle time, with frames that read what is read.
    fn idle(&self) {
        let began = std::time::Instant::now();
        while began.elapsed().as_millis() < 7000 {
            self.frame();
            self.evict(false);
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    }
}

fn went(t: &Texture) -> bool {
    unread_evicted(t.this()).is_some()
}

#[test]
#[ignore = "run by its parent, in a process of its own"]
fn turn_child() {
    if !here() {
        return;
    }
    let mut rig = Rig { heaps: Vec::new(), read: vec![1], bake: false };
    let (h, other) = (rig.heap(), rig.heap());
    let all: Vec<Texture> = (0..9).map(Texture::new).collect();
    let [a, b, c, d, e, f, g, i, j] = &all[..] else { unreachable!() };
    for (index, t, first) in
        [(1, a, 0), (2, b, 0), (3, b, 0), (4, b, 2), (5, c, 0), (6, d, 0), (7, e, 2), (8, f, 0), (10, g, 0), (11, i, 0), (12, a, 0), (13, j, 0)]
    {
        rig.write(h, index, t, first);
    }
    rig.write(other, 9, b, 0);
    let shown = [1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 12, 13];
    rig.until("the first uploads", 400, || shown.iter().all(|&s| rig.shows(h, s)) && rig.shows(other, 9));
    rig.idle();
    assert!(copies_landed() > 10);
    assert!(all.iter().all(Texture::has_copy), "nothing goes without pressure");

    // What no shader read goes, with its slots; what one did stays.
    rig.evict(true);
    assert!(a.has_copy() && rig.shows(h, 1) && rig.shows(h, 12), "the texture a shader reads every frame");
    for (n, t) in all.iter().enumerate().skip(1) {
        assert!(!t.has_copy() && went(t), "texture {n} was read by no shader for five seconds");
    }
    for s in [2, 3, 4, 5, 6, 7, 8, 10, 11, 13] {
        assert!(!descriptor::heap(h).host().unwrap().made(s), "slot {s} is null");
    }
    assert!(!descriptor::heap(other).host().unwrap().made(9));
    assert_eq!(parked_now(), 11);

    // The title writes its records again: parked still, and no copy made.
    for (index, t, first) in [(2, b, 0), (5, c, 0), (8, f, 0)] {
        rig.write(h, index, t, first);
    }
    // And into a slot that shows another texture, which it must not go on
    // showing.
    rig.write(h, 12, b, 0);
    rig.frames(40);
    let frame = crate::frame::current();
    for (index, t) in [(2, b), (5, c), (8, f)] {
        // (Why, if it is made: marks that do not cover it, or other bytes.)
        let went = unread_evicted(t.this());
        let print = went.and_then(|w| crate::texture::title_span(t.this(), w.first)).map(|(at, len)| crate::texture::fingerprint(at, len));
        let unread = went.map(|w| crate::feedback::unread_since(index, w.frame, frame));
        assert!(!t.has_copy(), "slot {index}: went {went:?}, unread {unread:?}, print {print:?}, frame {frame}");
    }
    assert!(!rig.shows(h, 2) && !rig.shows(h, 5) && !rig.shows(h, 8));
    assert!(!descriptor::heap(h).host().unwrap().made(12), "slot 12 goes on showing the texture written there before");
    assert_eq!(parked_now(), 12);

    // A shader reads one of a texture's slots: all of them come back, in
    // the other heap too.
    rig.read = vec![1, 3];
    let n = rig.until("a read slot", 60, || rig.shows(h, 3));
    let m = rig.until("its texture's others", 60, || [2, 3, 4, 12].iter().all(|&s| rig.shows(h, s)) && rig.shows(other, 9));
    eprintln!("REVIEW: read through slot 3: shown after {n} frames, the texture's other slots {m} later");
    assert!(b.has_copy() && !went(b) && b.on_the_card());
    assert!(n + m <= 20, "{n} + {m} frames");
    assert_eq!(parked_now(), 7);
    rig.read = vec![1];

    // Other contents in its memory and its record written: shown with no
    // shader reading it.
    c.fill(0, c.bytes, 1000);
    rig.write(h, 5, c, 0);
    let n = rig.until("recycled memory", 60, || rig.shows(h, 5));
    eprintln!("REVIEW: recycled memory shown after {n} frames, unread");
    assert!(c.on_the_card(), "the new contents");

    // A larger level asked for than the copy had: shown.
    rig.write(h, 7, e, 0);
    let n = rig.until("a larger level", 60, || rig.shows(h, 7));
    eprintln!("REVIEW: a larger level shown after {n} frames, unread");

    // The contents change only where the fingerprint does not look: parked
    // until a shader reads it, and then new.
    d.fill(24 << 10, 8 << 10, 1000);
    rig.write(h, 6, d, 0);
    rig.frames(40);
    assert!(!rig.shows(h, 6), "the fingerprint saw it");
    rig.read = vec![1, 6];
    let n = rig.until("what the fingerprint took for the same", 60, || rig.shows(h, 6));
    eprintln!("REVIEW: contents the fingerprint does not tell apart: black for {n} frames of reads, then new");
    assert!(d.on_the_card(), "old contents shown");
    assert!(n <= 20);
    rig.read = vec![1];

    // A bake makes it whatever the marks say.
    rig.write(h, 10, g, 0);
    rig.bake = true;
    rig.frame();
    rig.bake = false;
    rig.until("a bake's texture", 60, || rig.shows(h, 10));

    // The marks stop: nothing stays parked.
    assert!(!rig.shows(h, 8) && parked_now() > 0);
    (0..300).for_each(|_| crate::frame::test_advance());
    let n = rig.until("what was parked as the marks stopped", 60, || [8, 11, 13].iter().all(|&s| rig.shows(h, s)));
    eprintln!("REVIEW: marks stopped: all shown after {n} frames, {} parked", parked_now());
    assert_eq!(parked_now(), 0);
    alive();
}

#[test]
fn the_whole_turn_of_an_unread_texture() {
    // Uploads recorded in the lists, and on their preludes as the game has them.
    for prelude in ["0", "1"] {
        let mut all = SWITCHES.to_vec();
        all.push(("VICTORY_PRELUDE_UPLOADS", prelude));
        let (ok, text) = child("resource::review_mem::turn_child", &all);
        assert!(ok, "prelude uploads {prelude}: {text}");
    }
}

/// The same with D3D12's debug layer (builds with `diagnostics`, and where
/// Windows has it: the lines say whether it was there).
#[test]
fn the_whole_turn_by_the_debug_layer() {
    let mut all = SWITCHES.to_vec();
    all.push(("VICTORY_D3D12_DEBUG", "1"));
    let (ok, text) = child("resource::review_mem::turn_child", &all);
    assert!(ok, "{text}");
}

/// Counting alone lets nothing go that the switch off does not.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn counting_child() {
    if !here() {
        return;
    }
    let mut rig = Rig { heaps: Vec::new(), read: vec![1], bake: false };
    let h = rig.heap();
    let (a, b) = (Texture::new(1), Texture::new(2));
    rig.write(h, 1, &a, 0);
    rig.write(h, 2, &b, 0);
    rig.until("the first uploads", 400, || rig.shows(h, 1) && rig.shows(h, 2));
    rig.idle();
    rig.evict(true);
    assert!(a.has_copy() && b.has_copy() && rig.shows(h, 2) && parked_now() == 0);
    let [blocked, unread, bytes] = crate::feedback::UNREAD.each_ref().map(|n| n.load(std::sync::atomic::Ordering::Relaxed));
    assert_eq!((blocked, unread), (2, 1), "a is read, b is not");
    assert!(bytes > 0);
    alive();
}

#[test]
fn counting_lets_nothing_go() {
    let (ok, text) = child("resource::review_mem::counting_child", &[SWITCHES[0], SWITCHES[2], SWITCHES[3]]);
    assert!(ok, "{text}");
}

/// A heap that goes takes its parked slots along; one made after it, at its
/// address or not, has none, and the texture comes back through the other.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn heap_child() {
    if !here() {
        return;
    }
    let mut rig = Rig { heaps: Vec::new(), read: vec![1], bake: false };
    let (h, gone) = (rig.heap(), rig.heap());
    let (a, b) = (Texture::new(1), Texture::new(2));
    rig.write(h, 1, &a, 0);
    rig.write(h, 2, &b, 0);
    rig.write(gone, 2, &b, 0);
    rig.write(gone, 5, &b, 0);
    rig.until("the first uploads", 400, || rig.shows(h, 2) && rig.shows(gone, 2) && rig.shows(gone, 5));
    rig.idle();
    rig.evict(true);
    assert!(!b.has_copy() && parked_now() == 3);
    // With lists that name it on the way (the shaders' reads), too.
    rig.frame();
    assert_eq!(rig.heaps.pop(), Some(gone));
    slot::<extern "system" fn(This) -> u32>(gone, 0x10)(gone);
    assert_eq!(parked_now(), 1, "the heap's parked slots are gone with it");
    let mut again = rig.heap();
    let mut spare = Vec::new();
    for _ in 0..20 {
        if again == gone {
            break;
        }
        spare.push(again);
        again = rig.heap();
    }
    eprintln!("REVIEW: a heap at the old one's address: {}", again == gone);
    rig.heaps.retain(|x| !spare.contains(x));
    rig.frames(20);
    assert!((0..32).all(|s| !descriptor::heap(again).host().unwrap().made(s)), "nothing was written there");
    rig.read = vec![1, 2];
    rig.until("the texture, through the heap that stayed", 60, || rig.shows(h, 2));
    assert!((0..32).all(|s| !descriptor::heap(again).host().unwrap().made(s)));
    assert_eq!(parked_now(), 0);
    alive();
}

#[test]
fn a_heap_that_goes_takes_its_parked_slots_along() {
    let (ok, text) = child("resource::review_mem::heap_child", &SWITCHES);
    assert!(ok, "{text}");
}

/// The finding of `feedback_marks::review_mem` on the card: the title
/// streams something else in, the old copy goes, the title writes the record.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn between_child() {
    if !here() {
        return;
    }
    let mut rig = Rig { heaps: Vec::new(), read: vec![1], bake: false };
    let h = rig.heap();
    let (a, b) = (Texture::new(1), Texture::new(2));
    rig.write(h, 1, &a, 0);
    rig.write(h, 2, &b, 0);
    rig.until("the first uploads", 400, || rig.shows(h, 1) && rig.shows(h, 2));
    rig.idle();
    b.fill(0, b.bytes, 1000);
    rig.evict(true);
    assert!(!b.has_copy());
    rig.write(h, 2, &b, 0);
    rig.frames(40);
    assert!(rig.shows(h, 2), "what was streamed in waits for a shader to read it");
}

#[test]
fn what_is_streamed_in_before_the_old_copy_goes_is_shown_unread() {
    let (ok, text) = child("resource::review_mem::between_child", &SWITCHES);
    assert!(ok, "{text}");
}

/// A thread that makes a slot holds that slot's lock and takes the textures'
/// table's (a view of a placed texture not seen before): eviction of what the
/// slot shows takes the two apart, or both wait for good.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn order_child() {
    if !here() {
        return;
    }
    let mut rig = Rig { heaps: Vec::new(), read: vec![1], bake: false };
    let h = rig.heap();
    let (a, b) = (Texture::new(1), Texture::new(2));
    rig.write(h, 1, &a, 0);
    rig.write(h, 2, &b, 0);
    rig.until("the first uploads", 400, || rig.shows(h, 1) && rig.shows(h, 2));
    rig.idle();
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        if finished.recv_timeout(std::time::Duration::from_secs(20)).is_err() {
            eprintln!("REVIEW: eviction and the making of a slot wait for each other");
            std::process::exit(3);
        }
    });
    let fresh = Texture::new(3);
    let at = fresh.at as u64;
    let held = descriptor::heap(h).host().unwrap().test_hold_slot(2);
    std::thread::scope(|s| {
        let evicting = s.spawn(|| slot_evict(Some([100 << 30, 99 << 30, 0, 0]), 1000, 2, 0));
        // It is at the slot's lock by then.
        std::thread::sleep(std::time::Duration::from_millis(1500));
        assert!(!evicting.is_finished(), "the slot's lock is held");
        assert!(texture_at(at, &TEXTURE).is_some());
        drop(held);
        assert_eq!(evicting.join().unwrap().0, 1);
    });
    assert!(a.has_copy() && !b.has_copy());
    done.send(()).unwrap();
    alive();
}

#[test]
fn eviction_holds_no_table_at_a_slots_lock() {
    let (ok, text) = child("resource::review_mem::order_child", &SWITCHES);
    assert!(ok, "{text}");
}

/// With a bound of 1 MiB on the staging of textures nobody waits for: the
/// staging of textures draws read through a table all the time does not count
/// (it never goes, and the pass would stop for the run), and what the pass has
/// no staging for yet is not made at all.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn staging_child() {
    if !here() {
        return;
    }
    const MANY: usize = 31;
    let mut rig = Rig { heaps: Vec::new(), read: vec![1], bake: false };
    let h = rig.heap();
    let host = crate::host::host().unwrap();
    let tabled: Vec<Texture> = (0..16).map(Texture::new).collect();
    let draws = || {
        let list = host.new_list().unwrap();
        for t in &tabled {
            let copy = host_copy(t.this()).unwrap();
            crate::texture::upload(&list, t.this(), &copy.texture);
        }
        list.close();
        host.execute(&[&list]);
    };
    draws();
    let live = crate::texture::live_staging_bytes();
    assert!(live > 1 << 20, "{live}");
    let many: Vec<Texture> = (0..MANY).map(|i| Texture::new(100 + i)).collect();
    for (i, t) in many.iter().enumerate() {
        rig.write(h, i as u32 + 1, t, 0);
    }
    let shown = || (0..MANY).filter(|&i| rig.shows(h, i as u32 + 1)).count();
    let (mut first, mut frames) = (0, 0);
    for _ in 0..400 {
        draws();
        rig.frame();
        frames += 1;
        let made = many.iter().filter(|t| t.has_copy()).count();
        if first == 0 {
            first = made;
        }
        if shown() == MANY {
            break;
        }
    }
    eprintln!("REVIEW {live} bytes read through tables; {first} made in the first frame, {} of {MANY} shown after {frames} frames", shown());
    assert!((1..MANY / 2 + 1).contains(&first), "{first}");
    assert_eq!(shown(), MANY);
    assert!(many.iter().all(Texture::on_the_card));
    alive();
}

#[test]
fn staging_of_tables_stops_no_picked_texture() {
    let mut set = SWITCHES.to_vec();
    set.extend([("VICTORY_STAGING_MOST_MB", "1"), ("VICTORY_TEXTURE_POOL", "0")]);
    let (ok, text) = child("resource::review_mem::staging_child", &set);
    assert!(ok, "{text}");
}

/// A parked slot written again is looked at as one uploaded is: the looks
/// grow apart and end, they do not start over at each one.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn looks_child() {
    if !here() {
        return;
    }
    let mut rig = Rig { heaps: Vec::new(), read: vec![1], bake: false };
    let h = rig.heap();
    let (a, b) = (Texture::new(1), Texture::new(2));
    rig.write(h, 1, &a, 0);
    rig.write(h, 2, &b, 0);
    rig.until("the first uploads", 400, || rig.shows(h, 1) && rig.shows(h, 2));
    rig.idle();
    rig.evict(true);
    assert!(!b.has_copy());
    rig.write(h, 2, &b, 0);
    rig.frames(20);
    assert!(!rig.shows(h, 2) && parked_now() == 1);
    let began = std::time::Instant::now();
    while began.elapsed().as_millis() < 3000 {
        rig.frame();
    }
    let looks = descriptor::heap(h).host().unwrap().texture_slot_checked(2).map(|c| c.3);
    eprintln!("REVIEW: looks at a parked slot after three seconds: {looks:?}");
    assert!(!rig.shows(h, 2) && !b.has_copy());
    assert!(looks.is_none_or(|n| n >= 2), "{looks:?}");
    alive();
}

#[test]
fn looks_at_a_parked_slot_end() {
    let (ok, text) = child("resource::review_mem::looks_child", &SWITCHES);
    assert!(ok, "{text}");
}
