mod review;

use super::*;
use crate::ambient::{Pass, Role, Views, make, record};
use crate::indirect::tests::WarpHarness;
use windows::Win32::Graphics::Dxgi::Common::*;

type V = [f32; 3];

fn add(a: V, b: V, by: f32) -> V {
    [0, 1, 2].map(|i| a[i] + b[i] * by)
}

fn inner(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// A camera at `eye`, turned `yaw` about the upright axis from +y and
/// `pitch` up, in degrees.
fn stands(eye: V, yaw: f32, pitch: f32) -> Camera {
    let (yaw, pitch) = (yaw.to_radians(), pitch.to_radians());
    let forward = [-yaw.sin() * pitch.cos(), yaw.cos() * pitch.cos(), pitch.sin()];
    let right = [yaw.cos(), yaw.sin(), 0.0];
    let up = [yaw.sin() * pitch.sin(), -yaw.cos() * pitch.sin(), pitch.cos()];
    Camera { eye, right, up, forward, tan_y: 0.45, near: 0.15, turned_only: false }
}

/// The title's matrix for that camera: rows of a row vector's product, the
/// far plane at 10 km, with a jitter.
fn matrix(c: &Camera, aspect: f32, jitter: f32) -> [f32; 16] {
    let eye = c.eye.map(f64::from);
    let column = |v: V, by: f64, along: f64| -> ([f64; 3], f64) {
        let v = [0, 1, 2].map(|i| f64::from(v[i]) * by + f64::from(c.forward[i]) * along);
        (v, -dot(v, eye))
    };
    let (near, far) = (f64::from(c.near), 10_000.0);
    let high = 1.0 / f64::from(c.tan_y);
    let x = column(c.right, high / f64::from(aspect), f64::from(jitter));
    let y = column(c.up, high, f64::from(-jitter));
    let w = column(c.forward, 1.0, 0.0);
    let a = near / (near - far);
    let z = (w.0.map(|v| v * a), w.1 * a + far * near / (far - near));
    let mut m = [0.0; 16];
    for (k, (v, o)) in [x, y, z, w].into_iter().enumerate() {
        for i in 0..3 {
            m[4 * i + k] = v[i] as f32;
        }
        m[12 + k] = o as f32;
    }
    m
}

fn turned(m: &[f32; 16]) -> [f32; 16] {
    std::array::from_fn(|i| m[4 * (i % 4) + i / 4])
}

#[test]
fn settings() {
    assert_eq!(parse(""), Some(8.0));
    assert_eq!(parse("1"), Some(8.0));
    assert_eq!(parse("x"), Some(8.0));
    assert_eq!(parse("12"), Some(12.0));
    assert_eq!(parse("0"), None);
    assert_eq!(parse("off"), None);
}

/// Every camera is read out of its matrix, whichever way it lies.
#[test]
fn a_camera_is_read_out_of_its_matrix() {
    for (yaw, pitch) in [(0.3f32, 0.0f32), (37.0, -40.0), (181.0, 12.0), (-75.0, 80.0)] {
        for eye in [[12.0f32, -3.0, 1.7], [-2931.5, 4410.25, 31.0]] {
            let c = stands(eye, yaw, pitch);
            let m = matrix(&c, 16.0 / 9.0, 0.0007);
            for (m, columns) in [(m, true), (turned(&m), false)] {
                let found = Camera::of(&m, columns, 16.0 / 9.0).expect("a camera");
                for i in 0..3 {
                    assert!((found.eye[i] - c.eye[i]).abs() < 0.02, "{found:?} {c:?}");
                    assert!((found.forward[i] - c.forward[i]).abs() < 1e-3);
                    assert!((found.right[i] - c.right[i]).abs() < 1e-3);
                    assert!((found.up[i] - c.up[i]).abs() < 1e-3);
                }
                assert!((found.tan_y - 0.45).abs() < 1e-3 && (found.near - 0.15).abs() < 2e-3, "{found:?}");
                assert!(!found.turned_only);
                assert!(Camera::of(&m, !columns, 16.0 / 9.0).is_none());
                assert!(Camera::of(&m, columns, 1.0).is_none(), "another picture's");
            }
        }
    }
    // About the eye: only how it stands.
    assert!(Camera::of(&matrix(&stands([0.0; 3], 30.0, 5.0), 1.6, 0.0), true, 1.6).unwrap().turned_only);
}

/// What else lies in constants is none: a projection alone, a parallel one,
/// a world matrix, a depth that is not inverted, noise.
#[test]
fn other_matrices_are_no_camera() {
    let aspect = 16.0 / 9.0;
    let bytes = |m: &[f32; 16]| -> Vec<u8> { m.iter().flat_map(|v| v.to_le_bytes()).collect() };
    let projection = matrix(&stands([0.0; 3], 0.0, 0.0), aspect, 0.0);
    assert!(cameras(0, &bytes(&projection), aspect).is_empty());
    let mut parallel = projection;
    (parallel[3], parallel[7], parallel[11], parallel[15]) = (0.0, 0.0, 0.0, 1.0);
    let world = [0.8, 0.6, 0.0, 0.0, -0.6, 0.8, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 10.0, 20.0, 3.0, 1.0];
    let mut plain_depth = matrix(&stands([5.0, 2.0, 1.0], 20.0, 3.0), aspect, 0.0);
    for i in 0..4 {
        plain_depth[4 * i + 2] = plain_depth[4 * i + 3] - if i == 3 { 0.15 } else { 0.0 };
    }
    for m in [parallel, world, plain_depth, [0.0; 16], [1.0; 16], [f32::NAN; 16]] {
        assert!(cameras(0, &bytes(&m), aspect).is_empty(), "{m:?}");
    }
    let mut seed = 0x9e37_79b9u32;
    let noise: Vec<u8> = (0..1 << 20)
        .flat_map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            ((seed as f32 / u32::MAX as f32) * 2.0 - 1.0).to_le_bytes()
        })
        .collect();
    assert!(cameras(0, &noise, aspect).is_empty());
}

/// Of this frame's matrix and the frame before's, this frame's is settled on,
/// and read alone from then on.
#[test]
fn this_frames_camera_is_settled_on() {
    let aspect = 16.0 / 9.0;
    let at = |frame: i32| stands([frame as f32 * 0.05, 1.0, 1.7], frame as f32 * 1.5 + 10.0, -3.0);
    let mut search = Search::default();
    let reads = std::cell::Cell::new(0usize);
    for frame in 1..40 {
        // The frame before's lies first.
        let mut constants = vec![0u8; 1024];
        for (to, m) in [(0x100, matrix(&at(frame - 1), aspect, 0.0)), (0x200, matrix(&at(frame), aspect, 0.0))] {
            for (i, v) in m.iter().enumerate() {
                constants[to + 4 * i..to + 4 * i + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        let found = search
            .look(&[64, 1024], aspect, |buffer, from, bytes| {
                if buffer == 1 {
                    reads.set(reads.get() + bytes.len());
                    bytes.copy_from_slice(&constants[from..from + bytes.len()]);
                } else {
                    bytes.fill(0);
                }
                true
            })
            .expect("a camera");
        if frame >= 3 {
            let want = at(frame);
            assert!((found.eye[0] - want.eye[0]).abs() < 0.01, "frame {frame}: {found:?}, not {want:?}");
        }
    }
    assert_eq!(search.settled, Some(Spot { buffer: 1, at: 0x200, columns: true }));
    assert!(reads.get() < 16 * 1024, "{}", reads.get());
    // It went away: looked for again.
    for _ in 0..Search::GONE {
        let none = search.look(&[64], aspect, |_, _, bytes| {
            bytes.fill(0);
            true
        });
        assert!(none.is_none());
    }
    assert_eq!(search.settled, None);
}

/// A rectangle across `axis` that sends out `light`.
struct Sheet {
    axis: usize,
    at: f32,
    low: [f32; 2],
    high: [f32; 2],
    light: f32,
}

fn sheet(axis: usize, at: f32, low: [f32; 2], high: [f32; 2], light: f32) -> Sheet {
    Sheet { axis, at, low, high, light }
}

struct Scene {
    sheets: Vec<Sheet>,
    sky: f32,
}

impl Scene {
    /// How far along `d` from `o` something is, and what it sends out.
    fn hit(&self, o: V, d: V) -> (f32, f32) {
        let mut best = (f32::INFINITY, self.sky);
        for s in &self.sheets {
            if d[s.axis].abs() < 1e-9 {
                continue;
            }
            let t = (s.at - o[s.axis]) / d[s.axis];
            if t <= 1e-3 || t >= best.0 {
                continue;
            }
            let p = add(o, d, t);
            let (a, b) = ((s.axis + 1) % 3, (s.axis + 2) % 3);
            let (a, b) = (a.min(b), a.max(b));
            if p[a] >= s.low[0] && p[a] <= s.high[0] && p[b] >= s.low[1] && p[b] <= s.high[1] {
                best = (t, s.light);
            }
        }
        best
    }
}

const W: u32 = 320;
const H: u32 = 180;

/// The passes on the card, on pictures of a scene.
struct Bench {
    gpu: WarpHarness,
    pass: Pass,
    /// Depth, light, radiance, with their upload buffers.
    images: [(ID3D12Resource, ID3D12Resource, usize, DXGI_FORMAT, [u32; 2]); 3],
    back: (ID3D12Resource, usize),
    heap: ID3D12DescriptorHeap,
    step: u64,
    world: bool,
    /// Whether the camera is known.
    known: bool,
    ms: u64,
    used: bool,
    kept: bool,
}

fn pitch(width: u32, format: DXGI_FORMAT) -> u32 {
    let texel = if format == DXGI_FORMAT_R32G32B32A32_FLOAT { 16 } else { 4 };
    (width * texel).next_multiple_of(256)
}

fn placed(buffer: &ID3D12Resource, format: DXGI_FORMAT, size: [u32; 2]) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: borrowed for the copy alone; the struct does not release it.
        pResource: unsafe { std::mem::transmute_copy(buffer) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: format,
                    Width: size[0],
                    Height: size[1],
                    Depth: 1,
                    RowPitch: pitch(size[0], format),
                },
            },
        },
    }
}

fn whole(texture: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: as above.
        pResource: unsafe { std::mem::transmute_copy(texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
    }
}

impl Bench {
    /// `None`: no card.
    fn new(world: bool, size: [u32; 2]) -> Option<Self> {
        let gpu = WarpHarness::on(false)?;
        let pass = make(&gpu.device, true, |bytes| Some(gpu.default_uav(bytes))).expect("the passes");
        assert!(pass.world.is_some(), "the passes that keep the light around");
        // SAFETY: plain creations; buffers mapped as long as they live.
        unsafe {
            let buffer = |kind, bytes: u64, state| {
                let mut made: Option<ID3D12Resource> = None;
                gpu.device
                    .CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() },
                        D3D12_HEAP_FLAG_NONE,
                        &D3D12_RESOURCE_DESC {
                            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                            Width: bytes,
                            Height: 1,
                            DepthOrArraySize: 1,
                            MipLevels: 1,
                            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                            ..Default::default()
                        },
                        state,
                        None,
                        &mut made,
                    )
                    .unwrap();
                let made = made.unwrap();
                let mut data = std::ptr::null_mut();
                made.Map(0, None, Some(&mut data)).unwrap();
                (made, data as usize)
            };
            let image = |format, size: [u32; 2]| {
                let mut made: Option<ID3D12Resource> = None;
                gpu.device
                    .CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                        D3D12_HEAP_FLAG_NONE,
                        &D3D12_RESOURCE_DESC {
                            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                            Width: u64::from(size[0]),
                            Height: size[1],
                            DepthOrArraySize: 1,
                            MipLevels: 1,
                            Format: format,
                            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                            ..Default::default()
                        },
                        D3D12_RESOURCE_STATE_COPY_DEST,
                        None,
                        &mut made,
                    )
                    .unwrap();
                let bytes = u64::from(pitch(size[0], format)) * u64::from(size[1]);
                let (from, data) = buffer(D3D12_HEAP_TYPE_UPLOAD, bytes, D3D12_RESOURCE_STATE_GENERIC_READ);
                (made.unwrap(), from, data, format, size)
            };
            let images = [
                image(DXGI_FORMAT_R32_FLOAT, size),
                image(DXGI_FORMAT_R32_UINT, size),
                image(DXGI_FORMAT_R32G32B32A32_FLOAT, size.map(|v| v / 2)),
            ];
            let bytes = u64::from(pitch(size[0], DXGI_FORMAT_R32_UINT)) * u64::from(size[1]);
            let back = buffer(D3D12_HEAP_TYPE_READBACK, bytes, D3D12_RESOURCE_STATE_COPY_DEST);
            let heap: ID3D12DescriptorHeap = gpu
                .device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 3,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .unwrap();
            let step = u64::from(gpu.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV));
            let cpu = |i: u64| D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: heap.GetCPUDescriptorHandleForHeapStart().ptr + (i * step) as usize,
            };
            gpu.device.CreateShaderResourceView(&images[0].0, None, cpu(0));
            for i in [1, 2] {
                gpu.device.CreateUnorderedAccessView(&images[i as usize].0, None::<&ID3D12Resource>, None, cpu(i));
            }
            Some(Bench { gpu, pass, images, back, heap, step, world, known: true, ms: 1000, used: false, kept: false })
        }
    }

    fn put(&self, image: usize, texel: impl Fn(u32, u32) -> [f32; 4]) {
        let (_, _, data, format, size) = &self.images[image];
        let row = pitch(size[0], *format) as usize / 4;
        let each = if *format == DXGI_FORMAT_R32G32B32A32_FLOAT { 4 } else { 1 };
        for y in 0..size[1] {
            for x in 0..size[0] {
                let v = texel(x, y);
                for (k, v) in v.iter().take(each).enumerate() {
                    // SAFETY: inside the mapped upload buffer.
                    unsafe { (*data as *mut f32).add(y as usize * row + x as usize * each + k).write(*v) };
                }
            }
        }
    }

    fn views(&self, image: u64) -> Views {
        // SAFETY: a live heap.
        let at = |i: u64| D3D12_GPU_DESCRIPTOR_HANDLE {
            ptr: unsafe { self.heap.GetGPUDescriptorHandleForHeapStart() }.ptr + i * self.step,
        };
        let size = self.images[image as usize].4;
        Views { image: at(image), depth: at(0), size, slices: 1, depth_size: self.images[0].4 }
    }

    fn words(&self, role: Role, camera: &Camera, since: f32) -> [u32; WORDS] {
        let mut words = [0u32; WORDS];
        // The share 1, no creases, and what the camera is without the world.
        for (to, v) in words.iter_mut().zip([1.0, 0.0, 0.0, 0.6, camera.near, camera.tan_y]) {
            *to = f32::to_bits(v);
        }
        words[6] = self.images[0].4[0];
        words[7] = self.images[0].4[1];
        words[8] = 0.04f32.to_bits();
        words[9] = 4.0f32.to_bits();
        words[13] = 0.2f32.to_bits();
        if self.world {
            let forget = role == Role::Radiance && !self.kept;
            super::words(&mut words, 8.0, self.known.then_some(*camera), self.ms, since, forget);
        }
        words
    }

    fn passes(&self, role: Role, camera: &Camera, since: f32) {
        self.passes_with(role, camera, since, 0.0);
    }

    fn passes_with(&self, role: Role, camera: &Camera, since: f32, constant: f32) {
        let views = self.views(if matches!(role, Role::Radiance | Role::Miss) { 2 } else { 1 });
        let mut words = self.words(role, camera, since);
        words[1] = constant.to_bits();
        let world = self.pass.world.as_ref().filter(|_| self.world);
        // SAFETY: an open list; the bench's own objects, which outlive it.
        unsafe {
            self.gpu.list.SetDescriptorHeaps(&[Some(self.heap.clone())]);
            record(&self.gpu.list, &self.pass, world, role, &views, &words);
        }
    }

    /// The images in the states they are written in, or back.
    fn upload(&mut self) {
        let states = [
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        ];
        for ((texture, from, _, format, size), state) in self.images.iter().zip(states) {
            // SAFETY: an open list, live resources in the states named.
            unsafe {
                if self.used {
                    self.gpu.list.ResourceBarrier(&[crate::host::transition(texture, state, D3D12_RESOURCE_STATE_COPY_DEST)]);
                }
                self.gpu.list.CopyTextureRegion(&whole(texture), 0, 0, 0, &placed(from, *format, *size), None);
                self.gpu.list.ResourceBarrier(&[crate::host::transition(texture, D3D12_RESOURCE_STATE_COPY_DEST, state)]);
            }
        }
        self.used = true;
    }

    /// Frames of `scene` from `camera`, 33 ms apart: what the title resolves
    /// (`title`, everywhere) raised, then the frame's light kept.
    fn frames(&mut self, scene: &Scene, camera: &Camera, title: f32, n: u32) {
        let size = self.images[0].4;
        let ray = |x: f32, y: f32| -> V {
            let aspect = size[0] as f32 / size[1] as f32;
            let d = add(camera.forward, camera.right, (x * 2.0 - 1.0) * camera.tan_y * aspect);
            add(d, camera.up, (1.0 - y * 2.0) * camera.tan_y)
        };
        let pixel = |x: u32, y: u32, by: u32| {
            scene.hit(
                camera.eye,
                ray((x as f32 + 0.5) / (size[0] / by) as f32, (y as f32 + 0.5) / (size[1] / by) as f32),
            )
        };
        // (The ray's part along the view is 1: its length is the depth.)
        self.put(0, |x, y| [camera.near / pixel(x, y, 1).0, 0.0, 0.0, 0.0]);
        self.put(1, |_, _| [f32::from_bits(pack(title)), 0.0, 0.0, 0.0]);
        self.put(2, |x, y| {
            let light = pixel(x, y, 2).1;
            [light, light, light, 1.0]
        });
        for _ in 0..n {
            self.ms += 33;
            self.upload();
            // (No resolve is followed before the first keep.)
            if self.kept {
                self.passes(Role::Resolve, camera, 0.0);
            }
            self.passes(Role::Radiance, camera, 0.033);
            self.kept = true;
            self.gpu.submit_and_wait();
        }
    }

    /// The light at places of the world, as the last frame's resolve had it
    /// raised (`title` before it).
    fn light(&mut self, scene: &Scene, camera: &Camera, title: f32, at: &[V]) -> Vec<f32> {
        self.frames(scene, camera, title, 1);
        let size = self.images[1].4;
        let texture = self.images[1].0.clone();
        // SAFETY: as `upload`.
        unsafe {
            self.gpu.list.ResourceBarrier(&[crate::host::transition(
                &texture,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            self.gpu.list.CopyTextureRegion(&placed(&self.back.0, DXGI_FORMAT_R32_UINT, size), 0, 0, 0, &whole(&texture), None);
            self.gpu.list.ResourceBarrier(&[crate::host::transition(
                &texture,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            )]);
        }
        self.gpu.submit_and_wait();
        let row = pitch(size[0], DXGI_FORMAT_R32_UINT) as usize / 4;
        at.iter()
            .map(|&p| {
                let d = add(p, camera.eye, -1.0);
                let z = inner(d, camera.forward);
                let aspect = size[0] as f32 / size[1] as f32;
                let x = inner(d, camera.right) / (z * camera.tan_y * aspect);
                let y = -inner(d, camera.up) / (z * camera.tan_y);
                assert!(z > 0.0 && x.abs() < 0.97 && y.abs() < 0.97, "{p:?} is not in the picture: {x} {y}");
                // It is what is seen there.
                let (far, _) = scene.hit(camera.eye, d);
                assert!((far - 1.0).abs() < 0.02, "{p:?} is hidden ({far})");
                let (x, y) = (((x + 1.0) / 2.0 * size[0] as f32) as i32, ((y + 1.0) / 2.0 * size[1] as f32) as i32);
                let mut sum = 0.0;
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        // SAFETY: inside the mapped readback buffer.
                        let v = unsafe { *(self.back.1 as *const u32).add((y + dy) as usize * row + (x + dx) as usize) };
                        sum += (v >> 9 & 511) as f32 * ((v >> 27) as f32 - 24.0).exp2() / 9.0;
                    }
                }
                sum
            })
            .collect()
    }
}

/// Grey light in the resolve's format.
fn pack(v: f32) -> u32 {
    if v <= 0.0 {
        return 0;
    }
    let e = (v.log2().floor() as i32 + 16).clamp(0, 31);
    let m = ((v * ((24 - e) as f32).exp2() + 0.5) as u32).min(511);
    m | m << 9 | m << 18 | (e as u32) << 27
}

/// A dark deck under a bright sky, a house's wall beside it.
fn deck() -> Scene {
    Scene {
        sheets: vec![sheet(2, 0.0, [-60.0, -60.0], [60.0, 60.0], 0.01), sheet(0, 3.0, [-20.0, 0.0], [30.0, 5.0], 0.03)],
        sky: 1.0,
    }
}

/// On the card: the same place on the deck, the camera level, then turned
/// down until the sky is out of the picture and left there (the pictures of
/// the run: the deck went black); turned aside; and a step aside.
#[test]
fn the_estimate_stays_when_the_camera_turns() {
    let place = [[0.0, 6.0, 0.0]];
    let eye = [0.0, 0.0, 1.7];
    let (level, down, aside) = (stands(eye, 0.0, 0.0), stands(eye, 0.0, -38.0), stands(eye, 20.0, -5.0));
    let stepped = stands([-1.0, 0.5, 1.7], 0.0, -38.0);
    let scene = deck();
    let mut seen = Vec::new();
    for world in [true, false] {
        let Some(mut bench) = Bench::new(world, [W, H]) else {
            return; // no card
        };
        bench.frames(&scene, &level, 0.0, 60);
        let before = bench.light(&scene, &level, 0.0, &place)[0];
        bench.frames(&scene, &aside, 0.0, 30);
        let turned_aside = bench.light(&scene, &aside, 0.0, &place)[0];
        bench.frames(&scene, &level, 0.0, 30);
        let again = bench.light(&scene, &level, 0.0, &place)[0];
        bench.frames(&scene, &down, 0.0, 120);
        let turned_down = bench.light(&scene, &down, 0.0, &place)[0];
        bench.frames(&scene, &stepped, 0.0, 10);
        let step = bench.light(&scene, &stepped, 0.0, &place)[0];
        // The title's own light (the sky's, outdoors) with the camera down.
        let title = bench.light(&scene, &stepped, 0.8, &place)[0];
        eprintln!("world {world}: level {before}, aside {turned_aside}, level again {again}, down {turned_down}, a step {step}, the title's 0.8: {title}");
        seen.push([again, turned_aside, turned_down, step, title, before]);
    }
    let [world, picture] = [seen[0], seen[1]];
    assert!(world[0] > 0.1, "the sky lights the deck: {world:?}");
    for (what, v, by) in [("aside", world[1], 0.06), ("down", world[2], 0.05), ("a step", world[3], 0.06), ("at first", world[5], 0.08)] {
        assert!((v / world[0] - 1.0).abs() < by, "{what}: {world:?}");
    }
    // The title's own light is not taken away with the sky out of view.
    assert!(world[4] > 0.75, "{world:?}");
    // From the picture alone it went black, and took the title's light along.
    assert!(picture[2] < 0.1 * picture[0] && picture[4] < 0.2, "{picture:?}");
}

/// Without a camera in the constants the map is the picture's: no worse than
/// before, and nothing of one view carried into another at a wrong place.
#[test]
fn without_a_camera_it_is_the_pictures_light() {
    let Some(mut bench) = Bench::new(true, [W, H]) else {
        return; // no card
    };
    bench.known = false;
    let scene = deck();
    let eye = [0.0, 0.0, 1.7];
    let place = [[0.0, 6.0, 0.0]];
    let (level, down) = (stands(eye, 0.0, 0.0), stands(eye, 0.0, -38.0));
    let flat = |c: &Camera| Camera { near: 0.15, tan_y: c.tan_y, ..*c };
    bench.frames(&scene, &flat(&level), 0.0, 60);
    let before = bench.light(&scene, &level, 0.0, &place)[0];
    bench.frames(&scene, &flat(&down), 0.0, 120);
    let after = bench.light(&scene, &down, 0.0, &place)[0];
    eprintln!("no camera: level {before}, down {after}");
    assert!(before > 0.1 && after < 0.2 * before);
}

/// Two rooms side by side, a thin wall with a doorway between, and on the far
/// wall of the second a patch of sun.
fn rooms(patch: f32) -> Scene {
    let dim = 0.05;
    let (high, deep) = (2.6, 6.0);
    Scene {
        sheets: vec![
            sheet(2, 0.0, [-4.0, 0.0], [4.0, deep], dim),
            sheet(2, high, [-4.0, 0.0], [4.0, deep], dim),
            sheet(0, -4.0, [0.0, 0.0], [deep, high], dim),
            sheet(0, 4.0, [0.0, 0.0], [deep, high], dim),
            sheet(1, 0.0, [-4.0, 0.0], [4.0, high], dim),
            sheet(1, deep, [-4.0, 0.0], [4.0, high], dim),
            // The wall between, and its doorway.
            sheet(0, 0.0, [0.0, 0.0], [2.5, high], dim),
            sheet(0, 0.0, [3.5, 0.0], [deep, high], dim),
            sheet(0, 0.0, [2.5, 2.1], [3.5, high], dim),
            // The patch, a millimetre before the wall.
            sheet(0, 3.99, [5.0, 0.4], [5.8, 1.2], patch),
        ],
        sky: 0.0,
    }
}

/// On the card: a patch a hundred times the room (the run: it filled the
/// house). In its own room it lights what it sees, no more than a bounded
/// part of it; on the near side of the wall, next to nothing.
#[test]
fn a_patch_of_sun_lights_its_room_and_not_the_next() {
    let camera = stands([-3.0, 1.0, 1.6], -48.0, -8.0);
    // On the near face of the wall between; on the near room's floor beside
    // the door's line of sight; on the second room's floor by the patch.
    let places = [[-0.005, 4.4, 1.2], [-1.2, 4.4, 0.0], [2.6, 4.5, 0.0]];
    let mut at = Vec::new();
    for world in [true, false] {
        let mut of = Vec::new();
        for patch in [0.05, 5.0, 10.0] {
            let Some(mut bench) = Bench::new(world, [W, H]) else {
                return; // no card
            };
            let scene = rooms(patch);
            bench.frames(&scene, &camera, 0.0, 60);
            of.push(bench.light(&scene, &camera, 0.0, &places));
        }
        for k in 0..3 {
            eprintln!(
                "world {world}, place {:?}: without {}, the patch 100x: {} ({:.2}), 200x: {} ({:.2})",
                places[k],
                of[0][k],
                of[1][k],
                of[1][k] / of[0][k],
                of[2][k],
                of[2][k] / of[0][k],
            );
        }
        at.push(of);
    }
    let [world, picture] = [&at[0], &at[1]];
    let times = |of: &Vec<Vec<f32>>, patch: usize, place: usize| of[patch][place] / of[0][place];
    for place in [0, 1] {
        assert!(times(world, 1, place) < 1.05, "behind the wall, place {place}: {}", times(world, 1, place));
    }
    assert!(times(picture, 1, 1) > 1.25, "(the picture's: {})", times(picture, 1, 1));
    assert!((1.2..6.0).contains(&times(world, 1, 2)), "by the patch: {}", times(world, 1, 2));
    // Twice as bright: less than twice as much more.
    assert!(times(world, 2, 2) - 1.0 < 1.6 * (times(world, 1, 2) - 1.0));
    // And a room all of one light is of that light.
    for place in 0..3 {
        assert!((world[0][place] / 0.05 - 1.0).abs() < 0.05, "{}", world[0][place]);
    }
}

/// A lamp put out, the camera on it: gone from the estimate within a second;
/// and a cut to another place carries nothing along.
#[test]
fn what_is_seen_to_change_is_followed() {
    let Some(mut bench) = Bench::new(true, [W, H]) else {
        return; // no card
    };
    let camera = stands([-3.0, 1.0, 1.6], -48.0, -8.0);
    let place = [[2.6, 4.5, 0.0]];
    bench.frames(&rooms(5.0), &camera, 0.0, 60);
    let lit = bench.light(&rooms(5.0), &camera, 0.0, &place)[0];
    bench.frames(&rooms(0.05), &camera, 0.0, 45);
    let out = bench.light(&rooms(0.05), &camera, 0.0, &place)[0];
    assert!(lit > 1.2 * out && (out / 0.05 - 1.0).abs() < 0.1, "{lit} {out}");
    // Under the sky, then a kilometre off in the rooms.
    let outside = stands([1000.0, 0.0, 1.7], 0.0, 0.0);
    let sky = Scene { sheets: vec![], sky: 3.0 };
    bench.frames(&sky, &outside, 0.0, 60);
    bench.frames(&rooms(0.05), &camera, 0.0, 45);
    let back = bench.light(&rooms(0.05), &camera, 0.0, &place)[0];
    assert!((back / 0.05 - 1.0).abs() < 0.1, "{back}");
}

/// On the card, at 1080p: what a frame's passes take, from the picture alone
/// and with the world.
#[test]
fn the_cost() {
    const TIMES: u32 = 10;
    let mut took = Vec::new();
    for world in [false, true] {
        let Some(mut bench) = Bench::new(world, [1920, 1080]) else {
            return; // no card
        };
        let camera = stands([-3.0, 1.0, 1.6], -48.0, -8.0);
        bench.frames(&rooms(5.0), &camera, 0.0, 3);
        // SAFETY: plain creations, recording into an open list, a readback
        // buffer mapped after its submission ended.
        let mut of = [f64::INFINITY; 3];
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
            let stamp = |list: &ID3D12GraphicsCommandList, i| list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, i);
            let per_ms = bench.gpu.queue.GetTimestampFrequency().unwrap() as f64 / 1000.0;
            // The least of many: the card may be shared.
            for _ in 0..40 {
                for (i, (role, constant)) in [(Role::Radiance, 0.0f32), (Role::Resolve, 0.0), (Role::Resolve, 0.5)].into_iter().enumerate() {
                    stamp(&bench.gpu.list, 2 * i as u32);
                    for _ in 0..TIMES {
                        bench.passes_with(role, &camera, 0.033, constant);
                    }
                    stamp(&bench.gpu.list, 2 * i as u32 + 1);
                }
                bench.gpu.list.ResolveQueryData(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, 6, &bench.back.0, 0);
                bench.gpu.submit_and_wait();
                let ticks = std::slice::from_raw_parts(bench.back.1 as *const u64, 6);
                for (i, of) in of.iter_mut().enumerate() {
                    *of = of.min(ticks[2 * i + 1].saturating_sub(ticks[2 * i]) as f64 / per_ms / f64::from(TIMES));
                }
            }
        }
        // The raise with the constant: what any stand-in writes the image in.
        eprintln!(
            "world {world}: the keep {:.3} ms, the resolve (gather and raise) {:.3} ms, a constant written alone {:.3} ms",
            of[0], of[1], of[2],
        );
        took.push(of[0] + of[1]);
    }
    assert!(took[1] - took[0] < 0.3, "{took:?} ms");
    const { assert!(BYTES < 32 << 20) };
}

/// A room lit by its window alone, its walls sending out `a` of the light
/// they get, frame after frame with the stand-in's share: pressed together
/// (`squash`) the window still holds the room lit; held to a multiple of the
/// room it would go out, whatever the window is.
#[test]
fn a_room_lit_by_its_window_does_not_go_out() {
    let settle = |window: f32, spot: &dyn Fn(f32, f32) -> f32| {
        let (share, a, part) = (0.8f32, 0.5f32, 0.05f32);
        (0..3000).fold(0.1f32, |room, _| share * a * (part * spot(window, room) + (1.0 - part) * room))
    };
    let pressed = |v: f32, around: f32| if v > 8.0 * around { (v * 8.0 * around).sqrt() } else { v };
    let held = |v: f32, around: f32| v.min(8.0 * around);
    let (at_20, at_40) = (settle(20.0, &pressed), settle(40.0, &pressed));
    assert!(at_20 > 0.05, "{at_20}");
    // In proportion to the window.
    assert!((at_40 / at_20 - 2.0).abs() < 0.01, "{at_40} {at_20}");
    assert!(settle(20.0, &held) < 1e-6);
}
