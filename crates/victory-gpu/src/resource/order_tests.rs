//! The order lists are submitted in decides between the uploads of a title
//! texture and the host's own writes of it, whatever the order they were
//! recorded in (`crate::texture::ordered`). Each check runs in a process of its
//! own: settings are read once a process, and what the host wrote is the
//! process's.
use super::review_geom::{CHILD, COPIED, Location, Rig, TITLE, desc, here};
use super::*;
use crate::object::slot;

/// The game's settings that change how lists are recorded and sent
/// (`apps/victory/src/play.rs`).
const GAME: [(&str, &str); 8] = [
    ("VICTORY_THIN", "1"),
    ("VICTORY_JOIN_PARTS", "8"),
    ("VICTORY_RELAY", "2"),
    ("VICTORY_RELAY_COPY", "1"),
    ("VICTORY_WIDE_BACK", "1"),
    ("VICTORY_CARD_STEPS", "2"),
    ("VICTORY_UPLOAD_AHEAD", "1"),
    ("VICTORY_TEXTURE_POOL", "1"),
];

/// Runs the ignored test `name` of this module by itself, plainly and as the
/// game does.
fn children(name: &str) {
    for game in [false, true] {
        let mut run = std::process::Command::new(std::env::current_exe().unwrap());
        run.args(["--exact", &format!("resource::order_tests::{name}"), "--ignored", "--nocapture"])
            .env(CHILD, "1")
            .env("VICTORY_PRELUDE_UPLOADS", "1")
            .env_remove("VICTORY_PRELUDE_RECHECK")
            .env_remove("VICTORY_COPY_OVER_TITLE");
        if game {
            run.envs(GAME);
        }
        let out = run.output().unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success() && text.contains("1 passed"), "with the game's settings: {game}\n{text}");
    }
}

/// Another 8x8 texture.
fn other() -> This {
    let properties = HeapProperties { kind: 1, cpu_pages: 0, pool: 0, creation_nodes: 0, visible_nodes: 0 };
    let (null, mut out) = (std::ptr::null(), std::ptr::null());
    let d = desc(3, (8, 8, 1), 28, 1, 1, 0);
    assert_eq!(create_committed(null, &properties, 0, &d, 0, null.cast(), &RESOURCE_IIDS[0], &mut out), S_OK);
    out
}

fn fill(texture: This, with: u8) {
    let (_, at, bytes) = title_texture(texture).unwrap();
    // SAFETY: the texture's live title memory.
    unsafe { std::ptr::write_bytes(at as *mut u8, with, bytes) };
}

type Copy = extern "system" fn(This, *const Location, u32, u32, u32, *const Location, *const u8);

const ROWS: PlacedFootprint = PlacedFootprint { offset: 0, format: 28, width: 8, height: 8, depth: 1, row_pitch: 256 };

/// `list` reads `rig`'s texture: a copy out of it, by the title's own call.
fn sample(rig: &Rig, list: This) {
    let to = Location { resource: other(), kind: 0, footprint: ROWS };
    let from = Location { resource: rig.image, kind: 0, footprint: ROWS };
    slot::<Copy>(list, 0x80)(list, &to, 0, 0, 0, &from, std::ptr::null());
}

/// As [`Rig::copy`], of 2x2 texels to `(x, 0)` of level `level`.
fn copy_at(rig: &Rig, list: This, x: u32, level: u64) {
    let rows = PlacedFootprint { width: 2, height: 2, ..ROWS };
    let to = Location { resource: rig.image, kind: 0, footprint: PlacedFootprint { offset: level, ..rows } };
    let from = Location { resource: rig.source, kind: 1, footprint: rows };
    slot::<Copy>(list, 0x80)(list, &to, x, 0, 0, &from, std::ptr::null());
}

/// The copy of `size` texels is recorded first, the list that samples is
/// submitted first.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn copy_recorded_first_child() {
    if !here() {
        return;
    }
    let rig = Rig::new();
    let (copies, samples) = (rig.list(), rig.list());
    rig.copy(copies, 4);
    sample(&rig, samples);
    rig.submit(samples);
    rig.check(0, TITLE);
    rig.submit(copies);
    rig.check(4, TITLE);
}

#[test]
fn a_copy_recorded_first_and_submitted_later_holds_nothing_back() {
    children("copy_recorded_first_child");
}

/// A copy that is never submitted.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn never_submitted_child() {
    if !here() {
        return;
    }
    let rig = Rig::new();
    rig.copy(rig.list(), 4);
    let samples = rig.list();
    sample(&rig, samples);
    rig.submit(samples);
    rig.check(0, TITLE);
}

#[test]
fn a_copy_never_submitted_holds_nothing_back() {
    children("never_submitted_child");
}

/// A part copied, and behind it a list recorded before that samples.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn late_sampler_part_child() {
    if !here() {
        return;
    }
    let rig = Rig::new();
    let (samples, again, copies) = (rig.list(), rig.list(), rig.list());
    sample(&rig, samples);
    sample(&rig, again);
    rig.copy(copies, 4);
    rig.submit(copies);
    rig.check(4, 0);
    rig.submit(samples);
    rig.submit(again);
    rig.check(4, 0);
    // And one recorded now.
    let later = rig.list();
    sample(&rig, later);
    rig.submit(later);
    rig.check(4, 0);
}

#[test]
fn a_part_that_was_copied_is_not_written_over() {
    children("late_sampler_part_child");
}

/// Two lists copy into parts, recorded the other way round than submitted: the
/// zeros of the first copy come before both.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn two_copies_child() {
    if !here() {
        return;
    }
    let rig = Rig::new();
    let (second, first) = (rig.list(), rig.list());
    copy_at(&rig, second, 6, 0);
    copy_at(&rig, first, 0, 0);
    rig.submit(first);
    rig.submit(second);
    for (i, texel) in rig.read().into_iter().enumerate() {
        let (x, y) = (i % 8, i / 8);
        let copied = y < 2 && !(2..6).contains(&x);
        assert_eq!(texel, if copied { COPIED } else { 0 }, "texel ({x}, {y})");
    }
}

#[test]
fn the_first_copy_submitted_is_the_first() {
    children("two_copies_child");
}

/// One level is copied into, the other one is the title's: before the copy, in
/// the copy's list and in one recorded before both were submitted.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn one_level_child() {
    if !here() {
        return;
    }
    for same_list in [false, true] {
        let mut rig = Rig::new();
        let properties = HeapProperties { kind: 1, cpu_pages: 0, pool: 0, creation_nodes: 0, visible_nodes: 0 };
        let null = std::ptr::null();
        let d = desc(3, (8, 8, 1), 28, 2, 1, 0);
        assert_eq!(create_committed(null, &properties, 0, &d, 0, null.cast(), &RESOURCE_IIDS[0], &mut rig.image), S_OK);
        fill(rig.image, TITLE);
        let copies = rig.list();
        let samples = if same_list { copies } else { rig.list() };
        if !same_list {
            copy_at(&rig, copies, 0, 1);
        }
        sample(&rig, samples);
        if same_list {
            copy_at(&rig, copies, 0, 1);
        } else {
            rig.submit(samples);
        }
        rig.submit(copies);
        rig.check(0, TITLE);
    }
}

#[test]
fn a_copy_into_one_level_leaves_the_others_the_titles() {
    children("one_level_child");
}

/// What the title wrote since a draw sampled the texture is there around the
/// part a later list copies into.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn written_since_child() {
    if !here() {
        return;
    }
    let rig = Rig::new();
    let samples = rig.list();
    sample(&rig, samples);
    rig.submit(samples);
    fill(rig.image, 0x77);
    let copies = rig.list();
    rig.copy(copies, 4);
    rig.submit(copies);
    rig.check(4, 0x77);
}

#[test]
fn the_title_bytes_around_a_copy_are_the_last_ones() {
    children("written_since_child");
}

/// A bake's source, recorded before the copy into it and submitted after.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn bake_child() {
    // (Not through `VICTORY_THIN`: the flag is the recording thread's.)
    if !here() || std::env::var_os("VICTORY_THIN").is_some() {
        return;
    }
    let rig = Rig::new();
    let (bakes, copies) = (rig.list(), rig.list());
    crate::texture::BAKING.set(true);
    sample(&rig, bakes);
    crate::texture::BAKING.set(false);
    let source = other();
    fill(source, COPIED);
    slot::<extern "system" fn(This, This, This)>(copies, 0x88)(copies, rig.image, source);
    rig.submit(copies);
    rig.submit(bakes);
    rig.check(8, 0);
    // And a bake's own upload is made where nothing wrote the texture.
    let rig = Rig::new();
    let bakes = rig.list();
    crate::texture::BAKING.set(true);
    sample(&rig, bakes);
    crate::texture::BAKING.set(false);
    rig.submit(bakes);
    rig.check(0, TITLE);
}

#[test]
fn a_bakes_source_is_not_written_over() {
    children("bake_child");
}

/// A list that copies into a texture the title has released since, submitted
/// when another texture lies at its address.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn recycled_child() {
    // (With `VICTORY_THIN` the copy is translated when its list is submitted:
    // by then the address is the new texture's, and the copy goes there.)
    if !here() || std::env::var_os("VICTORY_THIN").is_some() {
        return;
    }
    // (Windows' heap hands free blocks of one size out at random, and the block
    // may be another thread's before it is a texture's: with another then.)
    let mut found = None;
    for _ in 0..16 {
        let rig = Rig::new();
        let copies = rig.list();
        rig.copy(copies, 4);
        let gone = rig.image;
        slot::<extern "system" fn(This) -> u32>(gone, 0x10)(gone);
        if (0..1000).any(|_| other() == gone) {
            found = Some((rig, copies));
            break;
        }
    }
    let (rig, copies) = found.expect("no texture came to lie at a released one's address");
    fill(rig.image, TITLE);
    rig.submit(copies);
    let samples = rig.list();
    sample(&rig, samples);
    rig.submit(samples);
    rig.check(0, TITLE);
}

#[test]
fn a_texture_at_a_released_ones_address_is_uploaded() {
    children("recycled_child");
}

/// The library that records into a title's list (`crate::external`) counts as
/// the list's write too.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn output_child() {
    if !here() || std::env::var_os("VICTORY_THIN").is_some() {
        return;
    }
    let rig = Rig::new();
    let (writes, samples) = (rig.list(), rig.list());
    crate::external::output_written(crate::list::host_list(writes).unwrap(), rig.image);
    sample(&rig, samples);
    rig.submit(samples);
    rig.check(0, TITLE);
    fill(rig.image, 0x77);
    rig.submit(writes);
    let after = rig.list();
    sample(&rig, after);
    rig.submit(after);
    rig.check(0, TITLE);
}

#[test]
fn a_librarys_output_is_the_hosts_from_its_list_on() {
    children("output_child");
}
