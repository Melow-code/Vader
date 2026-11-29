//! The reviewer's tests of the light kept in the world: what is and is not a
//! camera, what a wrong one does, the gain of the light coming back, changes
//! of the hour, numbers that are none, and the cost.

use super::*;

const WIDE: f32 = 16.0 / 9.0;

fn bytes_of(m: &[f32; 16]) -> Vec<u8> {
    m.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// The reversed depth of `matrix`, without a far plane.
fn endless(c: &Camera, aspect: f32) -> [f32; 16] {
    let mut m = matrix(c, aspect, 0.0);
    for i in 0..4 {
        m[4 * i + 2] = if i == 3 { c.near } else { 0.0 };
    }
    m
}

impl Bench {
    /// What lies at `count` vectors of the world's buffer from `first` on.
    fn kept(&mut self, first: u64, count: usize) -> Vec<[f32; 4]> {
        let kept = self.pass.world.as_ref().unwrap().kept.clone();
        self.bytes_of(&kept, first * 16, count)
    }

    fn bytes_of(&mut self, of: &ID3D12Resource, at: u64, count: usize) -> Vec<[f32; 4]> {
        assert!(count * 16 <= (pitch(self.images[1].4[0], DXGI_FORMAT_R32_UINT) * self.images[1].4[1]) as usize);
        // SAFETY: an open list; the buffer is in the common state between the
        // lists; the readback buffer is as long as is copied and read.
        unsafe {
            self.gpu.list.CopyBufferRegion(&self.back.0, 0, of, at, count as u64 * 16);
            self.gpu.submit_and_wait();
            std::slice::from_raw_parts(self.back.1 as *const [f32; 4], count).to_vec()
        }
    }

    /// The light's image as the last resolve left it (green).
    fn image(&mut self) -> Vec<f32> {
        let size = self.images[1].4;
        let texture = self.images[1].0.clone();
        // SAFETY: as `light`.
        unsafe {
            let barrier = |a, b| self.gpu.list.ResourceBarrier(&[crate::host::transition(&texture, a, b)]);
            barrier(D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE);
            self.gpu.list.CopyTextureRegion(&placed(&self.back.0, DXGI_FORMAT_R32_UINT, size), 0, 0, 0, &whole(&texture), None);
            barrier(D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        }
        self.gpu.submit_and_wait();
        let row = pitch(size[0], DXGI_FORMAT_R32_UINT) as usize / 4;
        (0..(size[0] * size[1]) as usize)
            .map(|i| {
                let (x, y) = (i % size[0] as usize, i / size[0] as usize);
                // SAFETY: inside the mapped readback buffer.
                let v = unsafe { *(self.back.1 as *const u32).add(y * row + x) };
                (v >> 9 & 511) as f32 * ((v >> 27) as f32 - 24.0).exp2()
            })
            .collect()
    }

    /// One frame whose surfaces send out `back` of the light the last resolve
    /// left there and what the scene's sheets send out of their own, by
    /// `own`; the light's image after it.
    fn fed(&mut self, scene: &Scene, camera: &Camera, light: &[f32], back: f32, own: f32) -> Vec<f32> {
        let size = self.images[0].4;
        let aspect = size[0] as f32 / size[1] as f32;
        let hit = |x: u32, y: u32, by: u32| {
            let (u, v) = ((x as f32 + 0.5) / (size[0] / by) as f32, (y as f32 + 0.5) / (size[1] / by) as f32);
            let d = add(camera.forward, camera.right, (u * 2.0 - 1.0) * camera.tan_y * aspect);
            scene.hit(camera.eye, add(d, camera.up, (1.0 - v * 2.0) * camera.tan_y))
        };
        self.put(0, |x, y| [camera.near / hit(x, y, 1).0, 0.0, 0.0, 0.0]);
        self.put(1, |_, _| [f32::from_bits(0); 4]);
        self.put(2, |x, y| {
            let at = (y * 2 * size[0] + x * 2) as usize;
            let out = back * light[at] + own * hit(x, y, 2).1;
            [out, out, out, 1.0]
        });
        self.ms += 33;
        self.upload();
        let first = !self.kept;
        if !first {
            self.passes(Role::Resolve, camera, 0.0);
        }
        self.passes(Role::Radiance, camera, 0.033);
        self.kept = true;
        self.gpu.submit_and_wait();
        if first { light.to_vec() } else { self.image() }
    }
}

/// What lies in the constants beside the camera's matrix: shadows, lights,
/// cubes' faces, interface, views alone, inverses. None is a camera.
#[test]
fn review_near_misses_are_no_camera() {
    let c = stands([310.0, -120.0, 14.0], 33.0, -12.0);
    let none = |what: &str, m: &[f32; 16]| {
        for columns in [true, false] {
            assert!(Camera::of(m, columns, WIDE).is_none(), "{what}, columns {columns}");
        }
    };
    none("a cube's face", &matrix(&c, 1.0, 0.0));
    none("a tall light", &matrix(&c, 1.0 / WIDE, 0.0));
    none("4:3", &matrix(&c, 4.0 / 3.0, 0.0));
    // A cascade: parallel along the same axes.
    let mut cascade = matrix(&c, WIDE, 0.0);
    for i in 0..4 {
        cascade[4 * i + 3] = if i == 3 { 1.0 } else { 0.0 };
    }
    none("a cascade", &cascade);
    // Depth not inverted, with and without a far plane.
    let mut plain = matrix(&c, WIDE, 0.0);
    for i in 0..4 {
        plain[4 * i + 2] = plain[4 * i + 3] * 1.0001 - if i == 3 { c.near } else { 0.0 };
    }
    none("plain depth", &plain);
    // The view alone.
    let mut view = [0.0f32; 16];
    for (k, v) in [c.right, c.up, c.forward].into_iter().enumerate() {
        for i in 0..3 {
            view[4 * i + k] = v[i];
        }
        view[12 + k] = -inner(v, c.eye);
    }
    view[15] = 1.0;
    none("a view", &view);
    none("a view, the other way", &turned(&view));
    // Scaled, as a matrix of a scaled world.
    none("scaled", &matrix(&c, WIDE, 0.0).map(|v| v * 1.1));
    // What lies half a matrix on.
    let two: Vec<f32> = matrix(&c, WIDE, 0.0).iter().chain(&matrix(&c, WIDE, 0.0)).copied().collect();
    for at in [4, 8, 12] {
        none("off by rows", two[at..at + 16].try_into().unwrap());
    }
    // And these are: no far plane, a jitter, long and short lenses.
    assert!(Camera::of(&endless(&c, WIDE), true, WIDE).is_some());
    for tan_y in [0.06f32, 0.3, 1.2] {
        let c = Camera { tan_y, ..c };
        assert!(Camera::of(&matrix(&c, WIDE, 0.001), true, WIDE).is_some(), "{tan_y}");
    }
    assert!(Camera::of(&matrix(&c, 1919.0 / 1080.0, 0.0), true, WIDE).is_some());
}

/// A mirror's or water's camera passes for one (nothing but its handedness
/// tells it apart): while the picture's own lies there too, that is taken,
/// wherever the mirror's lies.
#[test]
fn review_a_mirrored_camera_is_not_taken_before_the_pictures() {
    let mirrored = |c: &Camera| {
        // (In the water at z = 0.)
        let flip = |v: V| [v[0], v[1], -v[2]];
        Camera { eye: flip(c.eye), right: flip(c.right), up: flip(c.up), forward: flip(c.forward), ..*c }
    };
    let mut search = Search::default();
    for frame in 0..40 {
        let c = stands([frame as f32 * 0.1, 3.0, 1.7], 20.0 + frame as f32, -7.0);
        let mut constants = bytes_of(&matrix(&mirrored(&c), WIDE, 0.0));
        constants.extend(bytes_of(&matrix(&c, WIDE, 0.0)));
        let found = search
            .look(&[128], WIDE, |_, from, to| {
                to.copy_from_slice(&constants[from..from + to.len()]);
                true
            })
            .expect("a camera");
        assert!((found.eye[2] - 1.7).abs() < 0.01, "frame {frame}: {found:?}");
    }
    assert_eq!(search.settled.map(|s| s.at), Some(64));
}

/// Far from the world's middle, with a new jitter each frame, the frame
/// before's matrix before this frame's: this frame's is settled on, and a
/// camera that stands still is not taken for one that moves.
#[test]
fn review_the_search_far_out_with_a_jitter() {
    for far in [100.0f32, 3000.0, 9000.0] {
        let of = |frame: i32, moving: bool| {
            let t = if moving { frame as f32 } else { 0.0 };
            (stands([far + t * 0.05, -far, 30.0 + t * 0.01], t * 0.7 + 10.0, -3.0), if frame % 2 == 0 { 0.0006 } else { -0.0004 })
        };
        let run = |moving: bool, frames: i32| {
            let mut search = Search::default();
            for frame in 1..frames {
                let mut constants = Vec::new();
                for f in [frame - 1, frame] {
                    let (c, jitter) = of(f, moving);
                    constants.extend(bytes_of(&matrix(&c, WIDE, jitter)));
                }
                search.look(&[128], WIDE, |_, from, to| {
                    to.copy_from_slice(&constants[from..from + to.len()]);
                    true
                });
            }
            search
        };
        let still = run(false, 60);
        eprintln!("{far}: still: moved {} settled {:?} late {:?}", still.moved, still.settled, still.late);
        let moving = run(true, 60);
        eprintln!("{far}: moving: moved {} settled {:?}", moving.moved, moving.settled);
        assert_eq!(moving.settled.map(|s| s.at), Some(64), "{far}");
        assert_eq!(still.settled, None, "{far}");
    }
}

/// What a look costs the list's thread: settled (64 bytes), found and not
/// settled (the camera stands still), never found, with eight buffers as
/// big as are looked through.
#[test]
fn review_what_looking_costs() {
    let c = stands([310.0, -120.0, 14.0], 33.0, -12.0);
    let mut seed = 7u32;
    let mut constants: Vec<u8> = (0..LOOKED / 4)
        .flat_map(|i| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            // As constants are: noughts, ones, numbers near those.
            let v = match i % 4 {
                0 => 0.0,
                1 => 1.0,
                _ => (seed as f32 / u32::MAX as f32) * 2.0 - 1.0,
            };
            f32::to_le_bytes(v)
        })
        .collect();
    let read = |constants: &[u8], from: usize, to: &mut [u8]| {
        crate::host::read(constants[from..].as_ptr(), to.as_mut_ptr(), to.len())
    };
    let sizes = [LOOKED; 8];
    let time = |search: &mut Search, constants: &[u8], n: u32| {
        let began = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(search.look(&sizes, WIDE, |_, from, to| read(constants, from, to)));
        }
        began.elapsed().as_secs_f64() * 1e6 / f64::from(n)
    };
    let never = time(&mut Search::default(), &constants, 100);
    constants[4096..4160].copy_from_slice(&bytes_of(&matrix(&c, WIDE, 0.0)));
    let mut still = Search::default();
    let first = time(&mut still, &constants, 1);
    let found = time(&mut still, &constants, 320);
    still.settled = Some(Spot { buffer: 0, at: 4096, columns: true });
    let settled = time(&mut still, &constants, 1000);
    eprintln!("a look: never found {never:.1} us, found first {first:.1}, found and not settled {found:.1}, settled {settled:.1}");
    if !cfg!(debug_assertions) {
        assert!(settled < 5.0 && found < 60.0, "{settled} {found}");
    }
}

/// Two variants of the resolve a frame, with other constants: the place
/// settled on is not given up for the one that has none.
#[test]
fn review_two_programs_of_a_role_a_frame() {
    let mut search = Search::default();
    let full = std::cell::Cell::new(0usize);
    for frame in 0..200 {
        let c = stands([frame as f32 * 0.1, 3.0, 1.7], 20.0 + frame as f32, -7.0);
        let one = bytes_of(&matrix(&c, WIDE, 0.0));
        let other = vec![0u8; 8192];
        for constants in [&one, &other] {
            search.look(&[constants.len()], WIDE, |_, from, to| {
                full.set(full.get() + usize::from(to.len() > 64));
                to.copy_from_slice(&constants[from..from + to.len()]);
                true
            });
        }
    }
    eprintln!("full looks in 200 frames of two programs: {}", full.get());
    assert!(full.get() < 40);
}

/// A closed room, its near wall with a window in it that sends out 1.
fn closed(window: f32) -> Scene {
    let (wide, deep, high) = (4.0, 6.0, 2.6);
    Scene {
        sheets: vec![
            sheet(2, 0.0, [-wide, 0.0], [wide, deep], 0.0),
            sheet(2, high, [-wide, 0.0], [wide, deep], 0.0),
            sheet(0, -wide, [0.0, 0.0], [deep, high], 0.0),
            sheet(0, wide, [0.0, 0.0], [deep, high], 0.0),
            sheet(1, 0.0, [-wide, 0.0], [wide, high], 0.0),
            sheet(1, deep, [-wide, 0.0], [wide, high], 0.0),
            sheet(1, deep - 0.01, [-1.0, 0.9], [1.0, 2.1], window),
        ],
        sky: 0.0,
    }
}

/// On the card, the light coming back: every surface sends out `a` times 0.8
/// (the share) of what the last resolve gave it. With no light of its own a
/// room goes out; with a window it settles, and no higher than the sum of
/// the bounces. Then the bare gain (all sent back, nothing lost), from an
/// even light and from a patch, the view still and turning.
#[test]
fn review_the_light_coming_back_does_not_grow() {
    let Some(mut bench) = Bench::new(true, [W, H]) else {
        return; // no card
    };
    let scene = closed(1.0);
    let view = |i: i32| stands([-2.0 + (i as f32 * 0.3).sin() * 0.3, 1.0, 1.6], -15.0 + (i as f32 * 0.21).sin() * 40.0, -5.0);
    let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
    let most = |v: &[f32]| v.iter().copied().fold(0.0f32, f32::max);
    // The bare gain.
    for (what, patch, turning) in [("even, still", false, false), ("a patch, still", true, false), ("a patch, turning", true, true)] {
        let mut light: Vec<f32> = (0..W * H)
            .map(|i| if !patch || (i % W > 200 && i % W < 240 && i / W > 60 && i / W < 100) { 1.0 } else { 0.0 })
            .collect();
        let mut at = Vec::new();
        for i in 0..240 {
            light = bench.fed(&scene, &view(if turning { i } else { 0 }), &light, 1.0, 0.0);
            assert!(light.iter().all(|v| v.is_finite()));
            at.push((mean(&light), most(&light)));
        }
        let growth = (at[239].0 / at[119].0).powf(1.0 / 120.0);
        eprintln!("the bare gain, {what}: a frame {growth:.5} (mean {:?} -> {:?})", at[119], at[239]);
        assert!(growth < 1.02, "{what}: {growth}");
        bench.kept = false;
    }
    for a in [0.6f32, 0.75, 0.9, 0.97] {
        bench.kept = false;
        let mut light = vec![0.0; (W * H) as usize];
        let mut last = Vec::new();
        for i in 0..600 {
            light = bench.fed(&scene, &view(i), &light, 0.8 * a, 1.0);
            last.push((mean(&light), most(&light)));
        }
        let lit = last[599];
        for i in 0..300 {
            light = bench.fed(&scene, &view(i), &light, 0.8 * a, 0.0);
        }
        let out = mean(&light);
        eprintln!("a room that sends back {a}: {:?} at 300, {lit:?} at 600, the window gone for 10 s: {out}", last[300]);
        // No more than the window itself over what is lost.
        assert!(lit.1 < 1.0 / (1.0 - 0.8 * a), "{a}: {lit:?}");
        assert!(out < 0.5 * lit.0, "{a}: {out} of {lit:?}");
    }
}

/// On the card: the hour jumps (a thousandth of the light) with the camera
/// down on the deck, or the exposure the light is kept in changes; what the
/// memory of the sky behind is worth after a while, beside the picture's.
#[test]
fn review_the_hour_jumps() {
    let place = [[0.0, 6.0, 0.0]];
    let eye = [0.0, 0.0, 1.7];
    let (level, down) = (stands(eye, 0.0, 0.0), stands(eye, 0.0, -38.0));
    let dimmed = |by: f32| {
        let mut s = deck();
        s.sky *= by;
        s.sheets.iter_mut().for_each(|s| s.light *= by);
        s
    };
    let Some(mut bench) = Bench::new(true, [W, H]) else {
        return; // no card
    };
    bench.frames(&dimmed(0.001), &level, 0.0, 60);
    let truth = bench.light(&dimmed(0.001), &level, 0.0, &place)[0];
    bench.kept = false;
    bench.frames(&deck(), &level, 0.0, 60);
    let day = bench.light(&deck(), &level, 0.0, &place)[0];
    bench.frames(&deck(), &down, 0.0, 60);
    let mut at = Vec::new();
    for wait in [0u64, 10_000, 30_000, 60_000, 200_000, 600_000] {
        bench.ms += wait;
        bench.frames(&dimmed(0.001), &down, 0.0, 60);
        at.push(bench.light(&dimmed(0.001), &down, 0.0, &place)[0]);
    }
    bench.frames(&dimmed(0.001), &level, 0.0, 60);
    let again = bench.light(&dimmed(0.001), &level, 0.0, &place)[0];
    eprintln!("day {day}, night {truth}; down since: {at:?}; level again: {again}");
    // No brighter than the day's; in the end the day is forgotten; looked at
    // again, the night's.
    assert!(at.iter().all(|v| *v <= day * 1.05), "{at:?} {day}");
    // At once, all that is seen being darker at once.
    assert!(at[0] < 20.0 * truth && at[5] < 20.0 * truth, "{at:?}, night {truth}");
    assert!(again < 3.0 * truth, "{again}, night {truth}");
}

/// On the card: dusk falls frame by frame (nothing jumps), the camera down
/// all the while: the day behind goes in time. And a flash of two frames, the
/// camera down, leaves no less than the picture has of its own.
#[test]
fn review_dusk_and_a_flash() {
    let place = [[0.0, 6.0, 0.0]];
    let eye = [0.0, 0.0, 1.7];
    let (level, down) = (stands(eye, 0.0, 0.0), stands(eye, 0.0, -38.0));
    let lit = |by: f32| {
        let mut s = deck();
        s.sky *= by;
        s.sheets.iter_mut().for_each(|s| s.light *= by);
        s
    };
    let Some(mut bench) = Bench::new(true, [W, H]) else {
        return; // no card
    };
    bench.frames(&deck(), &level, 0.0, 60);
    let day = bench.light(&deck(), &level, 0.0, &place)[0];
    bench.frames(&deck(), &down, 0.0, 30);
    for i in 0..140 {
        bench.frames(&lit(0.95f32.powi(i)), &down, 0.0, 1);
    }
    let night = lit(0.95f32.powi(140));
    let mut at = Vec::new();
    for wait in [0u64, 30_000, 60_000, 120_000] {
        bench.ms += wait;
        bench.frames(&night, &down, 0.0, 30);
        at.push(bench.light(&night, &down, 0.0, &place)[0] / day);
    }
    eprintln!("dusk: of the day's light, after 0, 30, 90 and 210 s: {at:?}");
    assert!(at[3] < 0.02, "{at:?}");
    bench.kept = false;
    bench.frames(&deck(), &level, 0.0, 60);
    bench.frames(&deck(), &down, 0.0, 60);
    let before = bench.light(&deck(), &down, 0.0, &place)[0];
    bench.frames(&lit(50.0), &down, 0.0, 2);
    bench.frames(&deck(), &down, 0.0, 60);
    let after = bench.light(&deck(), &down, 0.0, &place)[0];
    eprintln!("a flash: before {before}, two seconds after {after}");
    assert!(after > 0.008 && after < 1.2 * before);
}

/// What the points gather and the raise makes of it is at most 1.21 times the
/// brightest light gathered: of a share 0.8 and surfaces that send out no
/// more than they get, less than all comes back. (The weights of the
/// directions are `1 + 1.2 (x - t)`, `t` their mean; what those under
/// nought take away is most, for a mean, at the ends, -1 and 1.)
#[test]
fn review_the_bound_of_the_gain() {
    let most = (0..=1000).map(|i| {
        let q = i as f64 / 1000.0;
        let t = 1.0 - 2.0 * q;
        1.0 + q * (-(1.0 + 1.2 * (-1.0 - t))).max(0.0)
    });
    let most = most.fold(0.0, f64::max);
    assert!(most < 1.21 && 0.8 * most < 1.0, "{most}");
}

/// On the card: a camera found, then not, then found, of which only how it
/// stands is known: the picture of the frames without one (as if it stood
/// along the axes) is not kept as the world's.
#[test]
fn review_frames_without_a_camera_leave_nothing() {
    let Some(mut bench) = Bench::new(true, [W, H]) else {
        return; // no card
    };
    // A bright sky ahead (north), dark ground all about.
    let scene = deck();
    let place = [[0.0, 6.0, 0.0]];
    // (The world is about the eye: the same scene, 1.7 m lower.)
    let eye = [0.0, 0.0, 1.7];
    let down = stands(eye, 0.0, -38.0);
    let up = stands(eye, 90.0, 35.0);
    let mut of = |flicker: bool| {
        bench.kept = false;
        bench.frames(&scene, &down, 0.0, 30);
        if flicker {
            // Up at the sky with no camera known.
            bench.known = false;
            bench.frames(&scene, &up, 0.0, 4);
            bench.known = true;
        }
        bench.frames(&scene, &down, 0.0, 2);
        bench.light(&scene, &down, 0.0, &place)[0]
    };
    let (without, with) = (of(false), of(true));
    eprintln!("never unknown {without}, after four frames without a camera {with}");
    assert!((with / without - 1.0).abs() < 0.5, "{without} {with}");
}

/// On the card: only reflections are estimated (`VICTORY_AMBIENT=0` with
/// `VICTORY_AMBIENT_SPECULAR`): no resolve is followed, and the picture is
/// placed in the world all the same.
#[test]
fn review_reflections_alone_place_the_picture() {
    let Some(mut bench) = Bench::new(true, [W, H]) else {
        return; // no card
    };
    let camera = stands([0.0, 0.0, 1.7], 0.0, 0.0);
    bench.frames(&deck(), &camera, 0.0, 1);
    for _ in 0..5 {
        bench.ms += 33;
        bench.upload();
        bench.passes(Role::Miss, &camera, 0.0);
        bench.passes(Role::Radiance, &camera, 0.033);
        bench.gpu.submit_and_wait();
    }
    let points = bench.pass.points.clone();
    let light: Vec<f32> = bench.bytes_of(&points, 55 * 160 * 48, 20 * 160 * 3).iter().step_by(3).map(|p| p[3]).collect();
    let (low, high) = light.iter().fold((f32::INFINITY, 0.0f32), |(l, h), v| (l.min(*v), h.max(*v)));
    eprintln!("points' light {low} to {high}");
    assert!(bench.kept(0, 1)[0][3] > 0.0, "placed");
    assert!(high > 1.05 * low, "each point has its own: {low} {high}");
}

/// On the card: the light of a frame whose resolve was not followed is not
/// laid on the surfaces placed for another view.
#[test]
fn review_light_is_laid_on_its_own_frames_surfaces() {
    let Some(mut bench) = Bench::new(true, [W, H]) else {
        return; // no card
    };
    let eye = [0.0, 0.0, 1.7];
    let place = [[0.0, 6.0, 0.0]];
    let (down, up) = (stands(eye, 0.0, -38.0), stands(eye, 180.0, 40.0));
    bench.frames(&deck(), &down, 0.0, 40);
    let before = bench.light(&deck(), &down, 0.0, &place)[0];
    // Ten frames of the sky, whose resolve runs unseen.
    for _ in 0..10 {
        bench.put(2, |_, _| [1.0; 4]);
        bench.ms += 33;
        bench.upload();
        bench.passes(Role::Radiance, &up, 0.033);
        bench.gpu.submit_and_wait();
    }
    let after = bench.light(&deck(), &down, 0.0, &place)[0];
    eprintln!("before {before}, after {after}");
    assert!((after / before - 1.0).abs() < 0.5, "{before} {after}");
}

/// On the card: numbers that are none in the light and the depth, and
/// infinities, leave only numbers behind, and nothing of them a second on.
#[test]
fn review_what_is_no_number_does_not_stay() {
    let Some(mut bench) = Bench::new(true, [W, H]) else {
        return; // no card
    };
    let camera = stands([-3.0, 1.0, 1.6], -48.0, -8.0);
    let place = [[2.6, 4.5, 0.0]];
    let scene = rooms(0.05);
    bench.frames(&scene, &camera, 0.0, 30);
    let before = bench.light(&scene, &camera, 0.0, &place)[0];
    let bad = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0, 0.0, 1e30, -0.0, 3.0];
    for round in 0..8usize {
        bench.put(0, |x, y| [bad[(x as usize / 9 + y as usize / 7 + round) % 8]; 4]);
        bench.put(1, |x, _| [f32::from_bits(if x % 2 == 0 { u32::MAX } else { 0 }); 4]);
        bench.put(2, |x, y| [bad[(x as usize / 5 + y as usize / 3 + round) % 8], 0.1, bad[round % 8], 1.0]);
        bench.ms += 33;
        bench.upload();
        bench.passes(Role::Resolve, &camera, 0.0);
        bench.passes(Role::Radiance, &camera, 0.033);
        bench.gpu.submit_and_wait();
    }
    for what in 0..2 {
        let cells = bench.pass.cells.clone();
        let mean = bench.bytes_of(&cells, 2304 * 16, 1)[0];
        assert!(mean.iter().all(|v| v.is_finite()), "{what}: the mean {mean:?}");
        for first in [8 + 2 * 2304, 8 + 2 * 2304 + 3 * 2304] {
            for (i, v) in bench.kept(first, 3 * 2304).iter().enumerate() {
                assert!(i % 3 == 2 || v.iter().all(|v| v.is_finite()), "{what}: place {} {v:?}", i / 3);
            }
        }
        let points = bench.pass.points.clone();
        assert!(bench.bytes_of(&points, 0, 12000).iter().flatten().all(|v| v.is_finite()), "{what}");
        if what == 0 {
            bench.frames(&scene, &camera, 0.0, 90);
        }
    }
    let after = bench.light(&scene, &camera, 0.0, &place)[0];
    eprintln!("before {before}, after {after}");
    assert!(after.is_finite() && (after / before - 1.0).abs() < 0.3, "{before} {after}");
}

/// On the card, no camera: beside the picture's own estimate, in scenes of
/// either kind, the fallback is of its order everywhere.
#[test]
fn review_without_a_camera_beside_the_pictures() {
    let scenes: [(&str, Scene, Camera); 4] = [
        ("the deck, level", deck(), stands([0.0, 0.0, 1.7], 0.0, 0.0)),
        ("the deck, down", deck(), stands([0.0, 0.0, 1.7], 0.0, -38.0)),
        ("the rooms, a patch", rooms(5.0), stands([-3.0, 1.0, 1.6], -48.0, -8.0)),
        ("the rooms", rooms(0.05), stands([-3.0, 1.0, 1.6], -48.0, -8.0)),
    ];
    let mut of = Vec::new();
    for world in [false, true] {
        for (_, scene, camera) in &scenes {
            let Some(mut bench) = Bench::new(world, [W, H]) else {
                return; // no card
            };
            bench.known = false;
            // (The words are the bench's own either way: 0.45, the camera's near.)
            bench.frames(scene, camera, 0.0, 60);
            let mut image = bench.image();
            image.sort_by(f32::total_cmp);
            let part = |p: f32| image[((image.len() - 1) as f32 * p) as usize];
            of.push([part(0.05), part(0.5), part(0.95), part(1.0)]);
            if camera.forward[2] == 0.0 {
                // And turned down, three frames on.
                bench.frames(scene, &stands([0.0, 0.0, 1.7], 0.0, -38.0), 0.0, 3);
                eprintln!("world {world}: down for 0.1 s: {}", bench.image()[(W * H * 3 / 4 + W / 2) as usize]);
            }
        }
    }
    for (i, (name, _, _)) in scenes.iter().enumerate() {
        eprintln!("{name}: the picture's {:?}, no camera {:?}", of[i], of[i + 4]);
    }
}

/// On the card: entering a room from under the sky, and a figure that stood
/// near the eye and went while it looked elsewhere.
#[test]
fn review_entering_a_room_and_ghosts() {
    let Some(mut bench) = Bench::new(true, [W, H]) else {
        return; // no card
    };
    // From 8 m before the rooms' near wall (they are closed): through it.
    let inside = stands([-3.0, 1.0, 1.6], -48.0, -8.0);
    let place = [[-1.2, 4.4, 0.0]];
    let mut outdoors = rooms(0.05);
    outdoors.sky = 3.0;
    for i in 0..60 {
        let t = i as f32 / 60.0;
        let c = stands([-3.0, -8.0 + 9.0 * t, 1.6], -48.0, -8.0);
        bench.frames(&outdoors, &c, 0.0, 1);
    }
    let mut at = Vec::new();
    for wait in [0, 30, 60, 300, 900] {
        bench.frames(&outdoors, &inside, 0.0, wait);
        at.push(bench.light(&outdoors, &inside, 0.0, &place)[0]);
    }
    eprintln!("a room of 0.05 entered from under a sky of 3: {at:?}");
    // A figure.
    let eye = [0.0, 0.0, 1.7];
    let (ahead, away) = (stands(eye, 0.0, -20.0), stands(eye, 180.0, -20.0));
    let mut figure = deck();
    figure.sheets.push(sheet(1, 1.5, [-0.5, 0.0], [0.5, 2.0], 0.02));
    bench.kept = false;
    bench.frames(&deck(), &ahead, 0.0, 60);
    let behind = [[0.0, -4.0, 0.0]];
    bench.frames(&deck(), &away, 0.0, 60);
    let never = bench.light(&deck(), &away, 0.0, &behind)[0];
    bench.kept = false;
    bench.frames(&figure, &ahead, 0.0, 60);
    bench.frames(&deck(), &away, 0.0, 60);
    let ghost = bench.light(&deck(), &away, 0.0, &behind)[0];
    bench.frames(&deck(), &ahead, 0.0, 60);
    bench.frames(&deck(), &away, 0.0, 60);
    let after = bench.light(&deck(), &away, 0.0, &behind)[0];
    eprintln!("no figure {never}, its ghost {ghost}, looked at again {after}");
    // (What of it stood at the picture's edge is never seen whole again.)
    assert!((0.4 * never..1.2 * never).contains(&ghost) && (after / never - 1.0).abs() < 0.25);
}

/// On the card: what a wrong camera for a while does (the frame before's, one
/// turned elsewhere, one that jumps about): how far off, and gone again.
#[test]
fn review_a_wrong_camera_is_bounded_and_goes() {
    let Some(mut bench) = Bench::new(true, [W, H]) else {
        return; // no card
    };
    let eye = [0.0, 0.0, 1.7];
    let place = [[0.0, 6.0, 0.0]];
    let level = stands(eye, 0.0, 0.0);
    bench.frames(&deck(), &level, 0.0, 60);
    let right = bench.light(&deck(), &level, 0.0, &place)[0];
    let most = |bench: &mut Bench| bench.image().iter().copied().fold(0.0f32, f32::max);
    for (what, wrong) in [
        ("turned about", stands(eye, 180.0, 0.0)),
        ("upside down", stands(eye, 0.0, -80.0)),
        ("8 m off", stands([8.0, 0.0, 1.7], 0.0, 0.0)),
        ("a kilometre off", stands([1000.0, 0.0, 1.7], 0.0, 0.0)),
    ] {
        // The picture is the right camera's, the words the wrong one's.
        bench.frames(&deck(), &level, 0.0, 1);
        for _ in 0..30 {
            bench.ms += 33;
            bench.upload();
            bench.passes(Role::Resolve, &wrong, 0.0);
            bench.passes(Role::Radiance, &wrong, 0.033);
            bench.gpu.submit_and_wait();
        }
        let top = most(&mut bench);
        bench.frames(&deck(), &level, 0.0, 30);
        let second = bench.light(&deck(), &level, 0.0, &place)[0];
        bench.ms += 60_000;
        bench.frames(&deck(), &level, 0.0, 30);
        let minute = bench.light(&deck(), &level, 0.0, &place)[0];
        bench.ms += 600_000;
        bench.frames(&deck(), &level, 0.0, 30);
        let ten = bench.light(&deck(), &level, 0.0, &place)[0];
        eprintln!("{what}: right {right}, most while wrong {top}, a second after {second}, a minute {minute}, ten {ten}");
        assert!(top <= 1.0 * 1.3, "{what}: {top}");
        assert!(ten > 0.5 * right && ten < 2.0 * right, "{what}: {right} {ten}");
        bench.kept = false;
        bench.frames(&deck(), &level, 0.0, 60);
    }
}

/// On the card: the cost with the map full (the view turned all the way
/// round in the open) and a picture all edges and grazing ground, at 1080p
/// and 1440p: the keep, the resolve, the reflections' gather.
#[test]
fn review_the_cost_of_a_full_map() {
    const TIMES: u32 = 10;
    for size in [[1920u32, 1080], [2560, 1440]] {
        for world in [false, true] {
            let Some(mut bench) = Bench::new(world, size) else {
                return; // no card
            };
            let scene = {
                let mut s = deck();
                s.sheets.iter_mut().for_each(|s| s.light = 0.5);
                s
            };
            // A bench of its own size is slow to fill: few frames a view.
            for yaw in 0..8 {
                for pitch in [-50.0f32, 0.0, 50.0] {
                    bench.frames(&scene, &stands([0.0, 0.0, 1.7], yaw as f32 * 45.0, pitch), 0.0, 1);
                }
            }
            let camera = stands([0.0, 0.0, 1.7], 0.0, -4.0);
            // All edges: near and far by turns.
            bench.put(0, |x, y| {
                let z = match (x / 2 + y / 2) % 3 {
                    0 => 0.7,
                    1 => 6.0 + (x % 97) as f32,
                    _ => 60.0 + (y % 61) as f32 * 9.0,
                };
                [camera.near / z, 0.0, 0.0, 0.0]
            });
            bench.upload();
            bench.gpu.submit_and_wait();
            let mut of = [f64::INFINITY; 3];
            // SAFETY: as `the_cost`.
            unsafe {
                let mut heap: Option<ID3D12QueryHeap> = None;
                bench
                    .gpu
                    .device
                    .CreateQueryHeap(
                        &D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 6, NodeMask: 0 },
                        &mut heap,
                    )
                    .unwrap();
                let heap = heap.unwrap();
                let per_ms = bench.gpu.queue.GetTimestampFrequency().unwrap() as f64 / 1000.0;
                for _ in 0..30 {
                    for (i, role) in [Role::Radiance, Role::Resolve, Role::Miss].into_iter().enumerate() {
                        bench.gpu.list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * i as u32);
                        for _ in 0..TIMES {
                            bench.passes_with(role, &camera, 0.033, 0.0);
                        }
                        bench.gpu.list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * i as u32 + 1);
                    }
                    bench.gpu.list.ResolveQueryData(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, 6, &bench.back.0, 0);
                    bench.gpu.submit_and_wait();
                    let ticks = std::slice::from_raw_parts(bench.back.1 as *const u64, 6);
                    for (i, of) in of.iter_mut().enumerate() {
                        *of = of.min(ticks[2 * i + 1].saturating_sub(ticks[2 * i]) as f64 / per_ms / f64::from(TIMES));
                    }
                }
            }
            eprintln!("{size:?} world {world}: keep {:.3}, resolve {:.3}, reflections {:.3} ms", of[0], of[1], of[2]);
        }
    }
}
