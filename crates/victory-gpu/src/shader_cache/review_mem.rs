//! Review of work/neo-memory: the cache keeps a pixel program's four forms
//! apart (plain, sample-masked, with the late depth test, both).
use super::*;

/// The key [`host_shader_as`] keeps a translation under.
fn key(masked: bool, late: bool) -> [u8; 32] {
    let _late = late.then(victory_shader::emit::late_depth);
    if masked {
        let mut key = blake3::Hasher::new();
        key.update(&build());
        key.update(b"pixel-mask");
        *key.finalize().as_bytes()
    } else {
        build()
    }
}

#[test]
fn the_four_forms_of_a_program_have_keys_of_their_own() {
    let keys = [key(false, false), key(true, false), key(false, true), key(true, true)];
    for (i, a) in keys.iter().enumerate() {
        for b in &keys[i + 1..] {
            assert_ne!(a, b);
        }
    }
    assert_eq!(key(false, false), keys[0], "as before the others");
    assert_eq!(build(), translation());
    // Another thread's late form is none of this one's.
    let _late = victory_shader::emit::late_depth();
    assert_eq!(std::thread::spawn(build).join().unwrap(), keys[0]);
    assert_eq!(build(), keys[2]);
}

/// With the cache: a form is served what was put in for it, never another's.
#[test]
fn a_form_is_never_served_anothers_translation() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(dir.path().to_path_buf()).unwrap();
    let shader = |n: u8| HostShader {
        stage: HwStage::Ps,
        dxil: vec![n; 8],
        user_data: vec![],
        samplers: vec![],
        static_samplers: vec![],
        root_cbvs: vec![],
        root_srvs: vec![],
        root_uavs: vec![],
        root_indexed_views: vec![],
    };
    let forms = [(false, false), (true, false), (false, true), (true, true)];
    for round in 0..2 {
        for (n, (masked, late)) in forms.into_iter().enumerate() {
            let got = cached(&cache, &key(masked, late), b"container", |_| {
                assert_eq!(round, 0, "served from the cache");
                Ok(shader(n as u8 + 1))
            })
            .unwrap();
            assert_eq!(got.dxil, vec![n as u8 + 1; 8]);
        }
    }
}
