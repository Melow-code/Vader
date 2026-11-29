//! Review of work/vader-neo147: `VICTORY_LONG_LOOPS` in the key, and the
//! container's name given to the translator on each way to a translation.
use super::*;

/// A console pixel program of two loops of 3,000 iterations
/// (`victory-shader`'s `review_neo147::print_the_container`), ours.
const PIXEL: &str = concat!(
    "4458424300000000000000000000000000000000010000006001000003000000",
    "2c0000003c00000076000000495347310800000000000000080000004f534731",
    "3200000001000000080000000000000028000000000000004000000003000000",
    "000000000f0000000000000053565f546172676574004458494ce20000000000",
    "0000000000000000000000000000000000000000000058444154010000002400",
    "00000d00000030000000b200000058424348030000009a00000000000000f40e",
    "000000000000789c730b0ef66564646078c2c700066c108ae1fdbeb5f788c119",
    "0cd8014c1e97f80aa87d3648720a0ce40319860f8c14681f0568e0ffffffff47",
    "03657081d138197c60344e061f188d93c10746e364f081d138197c60344e061f",
    "188d138641071a985bf6b134b234b0fce7dabf839b81e1cfffd6fd0dccadfb58",
    "1b591b5891c4587818ea587998eaf825187e30303230323034ee070007ce6667",
);

fn pixel() -> Vec<u8> {
    (0..PIXEL.len() / 2).map(|i| u8::from_str_radix(&PIXEL[2 * i..][..2], 16).unwrap()).collect()
}

const CHILD: &str = "REVIEW_NEO147_CHILD";

/// The lines a child of test `name` prints as `neo147=`, with the switch as given.
fn child(name: &str, switch: Option<&str>, dir: &str) -> Vec<String> {
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
    cmd.args([&format!("review_neo147::{name}"), "--nocapture", "--test-threads=1"]);
    cmd.env(CHILD, dir).env_remove("VICTORY_LONG_LOOPS");
    if let Some(v) = switch {
        cmd.env("VICTORY_LONG_LOOPS", v);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let lines: Vec<_> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .filter_map(|l| l.strip_prefix("neo147=").map(str::to_owned))
        .collect();
    assert!(!lines.is_empty());
    lines
}

#[test]
fn the_switch_is_in_the_key() {
    if std::env::var_os(CHILD).is_some() {
        println!("\nneo147={}", blake3::Hash::from_bytes(build()));
        return;
    }
    let key = |switch| child("the_switch_is_in_the_key", switch, "1");
    let keys = [None, Some("0"), Some("a467d848ace5810d"), Some("8992ac65c3b6b5eb")].map(key);
    for (i, a) in keys.iter().enumerate() {
        assert!(!keys[i + 1..].contains(a), "{i}");
    }
    assert_eq!(key(None), keys[0], "the same from run to run");
}

/// The plain form, the one under the sample mask and the linked ones: each
/// is told the container's name, and none is served from a cache filled
/// with the loops cut short.
#[test]
fn every_form_is_told_its_program_and_an_old_cache_does_not_serve_it() {
    if let Some(dir) = std::env::var_os(CHILD) {
        use_shader_cache(PathBuf::from(dir));
        let c = pixel();
        println!();
        for (form, shader) in [
            ("plain", host_shader(&c)),
            ("masked", host_shader_masked(&c)),
            ("linked", linked_shader(&c, MeshLink::Pixel, false)),
            ("linked masked", linked_shader(&c, MeshLink::Pixel, true)),
        ] {
            let dxil = shader.unwrap_or_else(|e| panic!("{form}: {e}")).dxil;
            println!("neo147={form} {}", blake3::hash(&dxil));
        }
        let (hits, misses) = counts();
        println!("neo147={hits} hits {misses} misses");
        return;
    }
    const NAME: &str = "every_form_is_told_its_program_and_an_old_cache_does_not_serve_it";
    let name = blake3::hash(&pixel()).to_hex()[..16].to_owned();
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path().join("shaders");
    let dir = dir.to_str().unwrap();
    let short = child(NAME, Some("0"), dir);
    let long = child(NAME, Some(&name), dir);
    assert_eq!(short.len(), 5);
    for form in 0..4 {
        assert_ne!(short[form], long[form], "told its name, and not the old entry");
    }
    assert_eq!([&short[4], &long[4]], ["0 hits 4 misses"; 2]);
    // The default list does not name it: as with none, under a key of its own.
    let default = child(NAME, None, dir);
    assert_eq!(default[..4], short[..4]);
    assert_eq!(default[4], "0 hits 4 misses");
    // And each is served its own again.
    assert_eq!(child(NAME, Some("0"), dir)[4], "4 hits 0 misses");
    let again = child(NAME, Some(&name), dir);
    assert_eq!((&again[..4], again[4].as_str()), (&long[..4], "4 hits 0 misses"));
}
