//! What the stand-in for the indirect light ([`crate::ambient`]) keeps of the
//! light around the eye, so that the estimate does not go with the view.
//!
//! The estimate was made of the surfaces in the picture: with the camera
//! turned down on a dark deck the sky and the water were gone from it, the
//! deck went black, and the title's own light, held to a multiple of the
//! estimate, with it. And every cell of the picture lit every point, whatever
//! stood between: a patch of sun in one room filled the next.
//!
//! Here the light of the visible surfaces goes into a map of the directions
//! around the eye (an octahedral one, 48x48, axes of the world), each place
//! with the surface seen there: where it is in the world, its normal, its
//! area, its light, when it was last seen. What leaves the picture stays.
//! When the eye moves, the places are sorted into the directions anew (the
//! nearest surface wins). Every point of the gather sums the map's surfaces
//! (in 24x24 parts) by the solid angle they cover of its surroundings, those
//! that face it and that nothing in the map stands before: the map is also
//! the distance to the first surface each way, so a place along the line that
//! lies behind it is behind a wall. What is behind a wall counts neither as
//! light nor as dark: the point takes the mean of what it is known to see.
//!
//! Bright spots are pressed together before that: light over `squash` times
//! the surroundings' (a geometric mean) counts by its square root above it.
//! Not held to a multiple: held, a room lit by its window alone has no
//! fixed light to settle at and goes out frame by frame.
//!
//! It needs the camera. The title names none to its upscaler, so it is looked
//! for in the constants of the programs the stand-in follows, by what a
//! view-projection matrix must be ([`Camera::of`]); the log says where it was
//! found. Not found, the map is what the picture shows, as before, but for
//! the walls and the bright spots.
//!
//! The same idea is in print as screen-space radiance caching with a world
//! cache and in "Surfel" global illumination; no other port keeps anything
//! of what left the picture (Neo, VIctory-NVIDIA and Mandy the picture's slow
//! mean; Belobug, Neptune and xcl a level that follows the sky's mean). That
//! the mean goes by the clock is avatarmanz's (VIctory-7900XTX b4ba4bb,
//! 9576c45), the wide groups CLHelper's (VIctory-NVIDIA d5788d50).

use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

/// Places of the map, and the bytes of the passes' buffer: eight of state,
/// two a cell of the picture, three a place twice over, three a part, two
/// a group of the settling, and a dword a place.
const PLACES: u64 = 48 * 48;
const VECTORS: u64 = 8 + 2 * 64 * 36 + 2 * 3 * PLACES + 3 * 24 * 24 + 2 * 36;
pub(super) const BYTES: u64 = VECTORS * 16 + PLACES * 4;
/// Where the dwords begin.
pub(super) const NEAREST: u64 = VECTORS * 16;

/// Root constants of the stand-in's passes: the thirteen there were, then
/// these passes' own (`words`).
pub(super) const WORDS: usize = 32;

/// `VICTORY_AMBIENT_WORLD=0`: the estimate from the picture alone, as before;
/// a number over 1: how many times the surroundings' light a spot may be
/// before it counts by its square root (8).
pub(super) fn squash() -> Option<f32> {
    static SET: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
    *SET.get_or_init(|| parse(&std::env::var("VICTORY_AMBIENT_WORLD").unwrap_or_default()))
}

fn parse(set: &str) -> Option<f32> {
    match set.trim() {
        "0" | "off" => None,
        set => Some(set.parse().ok().filter(|v: &f32| v.is_finite() && *v > 1.0).unwrap_or(8.0)),
    }
}

/// The passes' source, after [`super::SOURCE`].
pub(super) const SOURCE: &str = r#"
#if defined(W_PLACE) || defined(W_SORT) || defined(W_INJECT) || defined(W_SETTLE) || defined(W_PARTS) || defined(W_GATHER)
#define WX 48
#define PLACES (WX * WX)
#define AX 24
#define PLACED 8
#define OLD (PLACED + 2 * CELLS)
#define NEW (OLD + 3 * PLACES)
#define PARTS (NEW + 3 * PLACES)
#define SUMS (PARTS + 3 * AX * AX)
#define NONE 0xffffffffu
RWStructuredBuffer<uint> nearest : register(u4);

// Directions as a square: the octahedron unfolded.
float2 fold(float3 d) {
    d /= abs(d.x) + abs(d.y) + abs(d.z);
    return d.z >= 0.0 ? d.xy : (1.0 - abs(d.yx)) * float2(d.x >= 0.0 ? 1.0 : -1.0, d.y >= 0.0 ? 1.0 : -1.0);
}
float3 unfold(float2 p) {
    float3 d = float3(p, 1.0 - abs(p.x) - abs(p.y));
    if (d.z < 0.0) d.xy = (1.0 - abs(d.yx)) * float2(d.x >= 0.0 ? 1.0 : -1.0, d.y >= 0.0 ? 1.0 : -1.0);
    return d;
}
uint place_of(float3 d) {
    uint2 t = min(uint2(saturate(fold(d) * 0.5 + 0.5) * WX), uint2(WX - 1, WX - 1));
    return t.y * WX + t.x;
}
// The solid angle of a place.
float solid(uint at) {
    float3 d = unfold((float2(at % WX, at / WX) + 0.5) / WX * 2.0 - 1.0);
    float l = length(d);
    return 4.0 / (WX * WX) / (l * l * l);
}
// How much a surface seen that long ago counts: all of it at first (a view
// turned away must not move the estimate), a third for long, in the end
// nothing (it may be another hour's, or never have been there).
#define FORGOTTEN (10.0 * fade)
float kept_of(float last) {
    float since = max(now - last, 0.0);
    return max(exp(-max(since - 0.5 * fade, 0.0) / fade), 0.3 * saturate(2.0 - since / (0.5 * FORGOTTEN)));
}
// The surfaces were placed, and their light is not laid on them yet (2: it
// is; another frame's is not theirs).
bool placed_anew() {
    return world[0].w > 0.0 && world[0].w < 1.5;
}
#endif

#ifdef W_PLACE
// The picture's cells in the world, and the camera they were seen by: the
// light that comes next (the keep) is of this frame.
[RootSignature(RS)]
[numthreads(8, 4, 1)]
void place_world(uint3 at : SV_DispatchThreadID) {
    float2 size = float2(width, height);
    int2 p = int2((float2(at.xy) + 0.5) * size / float2(CX, CY));
    float3 c = seen(p, size);
    float3 l = seen(p + int2(-1, 0), size), r = seen(p + int2(1, 0), size);
    float3 u = seen(p + int2(0, -1), size), d = seen(p + int2(0, 1), size);
    float3 dx = abs(l.z - c.z) < abs(r.z - c.z) ? c - l : r - c;
    float3 dy = abs(u.z - c.z) < abs(d.z - c.z) ? c - u : d - c;
    float3 n = normalize(cross(dy, dx) + float3(0, 0, -1e-9));
    if (dot(n, c) > 0.0) n = -n;
    // The sky has no normal.
    if (c.z >= 999.0) n = 0.0;
    uint i = PLACED + 2 * (at.y * CX + at.x);
    world[i] = float4(eye + c.x * right + c.y * up + c.z * fwd, c.z);
    world[i + 1] = float4(n.x * right + n.y * up + n.z * fwd, 0.0);
    if (all(at.xy == 0)) {
        world[0] = float4(eye, 1.0);
        world[1] = float4(right, tan_y * size.x / size.y);
        world[2] = float4(up, tan_y);
        world[3] = float4(fwd, float(flags & 1));
    }
}
#endif

#ifdef W_SORT
// What was kept, into the directions from where the eye is now.
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void sort(uint3 at : SV_DispatchThreadID) {
    if ((flags & 2) != 0 || world[0].w == 0.0) return;
    // Not from, nor to, a picture whose camera is not known: its axes are not
    // the world's. Nor over a change of all the light there is (`mean_world`).
    if (placed_anew() && (world[3].w == 0.0 || world[5].x == 0.0)) return;
    if (world[5].y != 0.0) return;
    float4 was = world[OLD + 3 * at.x];
    if (was.w <= 0.0 || now - world[OLD + 3 * at.x + 1].w >= FORGOTTEN) return;
    // Another place altogether (a cut, a journey): nothing is kept.
    float3 moved = world[0].xyz - world[4].xyz;
    if (dot(moved, moved) > 25.0 * 25.0) return;
    float3 d = was.xyz - world[0].xyz;
    float far = length(d);
    if (far < 0.05) return;
    InterlockedMin(nearest[place_of(d)], (uint(min(far, 1000.0) * 1000.0) << 12) | at.x);
}
#endif

#ifdef W_INJECT
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void inject(uint3 at : SV_DispatchThreadID) {
    uint i = at.y * WX + at.x;
    uint to = NEW + 3 * i;
    bool has = false;
    uint key = nearest[i];
    float4 a = 0, b = 0, c = 0;
    if (key != NONE && (flags & 2) == 0) {
        uint from = OLD + 3 * (key & 4095);
        a = world[from];
        b = world[from + 1];
        c = world[from + 2];
        c.w = length(a.xyz - world[0].xyz);
        has = true;
    }
    float3 light = 0, where = 0, n = 0;
    float counted = 0, valid = 0, deep = 0;
    if (placed_anew()) {
        // The middle one first: the others count if they are about as far.
        for (int k = 0; k < 9; k++) {
            int m = k == 0 ? 4 : (k <= 4 ? k - 1 : k);
            float2 o = (float2(at.xy) + (float2(m % 3, m / 3) + 0.5) / 3.0) / WX * 2.0 - 1.0;
            float3 d = unfold(o);
            float3 v = float3(dot(d, world[1].xyz), dot(d, world[2].xyz), dot(d, world[3].xyz));
            if (v.z <= 0.0) continue;
            float2 ndc = float2(v.x / (v.z * world[1].w), -v.y / (v.z * world[2].w));
            if (any(abs(ndc) >= 1.0)) continue;
            uint2 cell = min(uint2((ndc * 0.5 + 0.5) * float2(CX, CY)), uint2(CX - 1, CY - 1));
            uint s = cell.y * CX + cell.x;
            float4 p = world[PLACED + 2 * s];
            valid += 1.0;
            if (counted == 0.0) deep = p.w;
            if (abs(p.w - deep) > 0.15 * deep) continue;
            light += cells[s].rgb;
            where += p.xyz;
            n += world[PLACED + 2 * s + 1].xyz;
            counted += 1.0;
        }
    }
    // (A place half out of the picture keeps what was seen of it whole.)
    if (counted > 0.0 && (valid >= 5.0 || !has)) {
        light /= counted;
        where /= counted;
        n /= max(length(n), 1e-6);
        float3 d = where - world[0].xyz;
        float far = max(length(d), 1e-3);
        float facing = dot(n, n) < 0.5 ? 1.0 : max(abs(dot(n, d)) / far, 0.15);
        if (has && distance(where, a.xyz) < 0.15 * far) light = lerp(b.rgb, light, rate);
        a = float4(where, solid(i) * far * far / facing);
        b = float4(light, now);
        c = float4(n, far);
    }
    world[to] = a;
    world[to + 1] = b;
    world[to + 2] = c;
}
#endif

#ifdef W_SETTLE
groupshared float4 sums[64];
groupshared float4 logs[64];
// The map is the old one from here on; what it sends out on the mean, a
// group of places each.
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void settle(uint3 at : SV_DispatchThreadID, uint i : SV_GroupIndex, uint3 group : SV_GroupID) {
    uint t = at.x;
    float4 a = world[NEW + 3 * t], b = world[NEW + 3 * t + 1];
    // How the light of a surface seen before and now has changed: what it is
    // now, before it was followed (`rate`), over what was kept of it.
    float4 old = world[OLD + 3 * t];
    float2 change = 0;
    if (a.w > 0.0 && old.w > 0.0 && b.w == now && distance(a.xyz, old.xyz) < 0.15 * world[NEW + 3 * t + 2].w) {
        float kept = max(dot(world[OLD + 3 * t + 1].rgb, LUMA), 1e-6);
        float seen_now = max(kept + (dot(b.rgb, LUMA) - kept) / max(rate, 1e-3), 1e-6);
        change = float2(clamp(log(seen_now / kept), -7.0, 7.0), 1.0) * solid(t);
    }
    world[OLD + 3 * t] = a;
    world[OLD + 3 * t + 1] = b;
    world[OLD + 3 * t + 2] = world[NEW + 3 * t + 2];
    nearest[t] = NONE;
    float w = a.w > 0.0 ? solid(t) * kept_of(b.w) : 0.0;
    sums[i] = float4(b.rgb, 1.0) * w;
    logs[i] = float4(float2(log(max(dot(b.rgb, LUMA), 1e-6)), 1.0) * w, change);
    for (uint step = 32; step > 0; step >>= 1) {
        GroupMemoryBarrierWithGroupSync();
        if (i < step) { sums[i] += sums[i + step]; logs[i] += logs[i + step]; }
    }
    GroupMemoryBarrierWithGroupSync();
    if (i != 0) return;
    world[SUMS + 2 * group.x] = sums[0];
    world[SUMS + 2 * group.x + 1] = logs[0];
}
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void mean_world() {
    float4 sum = 0;
    float2 low = 0, change = 0;
    for (uint g = 0; g < PLACES / 64; g++) {
        sum += world[SUMS + 2 * g];
        low += world[SUMS + 2 * g + 1].xy;
        change += world[SUMS + 2 * g + 1].zw;
    }
    if (sum.w <= 0.0) {
        // Nothing placed yet: the picture.
        for (uint c = 0; c < CELLS; c++) {
            sum += float4(cells[c].rgb, 1.0);
            low += float2(log(max(dot(cells[c].rgb, LUMA), 1e-6)), 1.0);
        }
    }
    float4 was = cells[CELLS];
    float3 mean = sum.rgb / sum.w;
    // (After a cut too.)
    float3 moved = world[0].xyz - world[4].xyz;
    bool fresh = was.a <= 0.0 || (flags & 2) != 0 || dot(moved, moved) > 25.0 * 25.0;
    // (And from a map of the picture alone to one of the world, or back.)
    fresh = fresh || (placed_anew() && (world[3].w == 0.0) != (world[5].x == 0.0));
    cells[CELLS] = float4(fresh ? mean : lerp(was.rgb, mean, follow), 1.0);
    float low_mean = exp(low.x / low.y);
    float low_was = world[4].w;
    world[4] = float4(world[0].xyz, low_was > 0.0 && !fresh ? lerp(low_was, low_mean, follow) : low_mean);
    // All that is seen at once eight times brighter or darker than it was (the
    // hour has jumped, the lights went out): what is not seen has most likely
    // changed as well, and is not kept (the picture is what there is). A tenth
    // of a steradian says so at the least.
    bool other = change.y > 0.1 && abs(change.x) > 2.08 * change.y;
    // (Whether the map is the world's, and whether to forget it.)
    if (placed_anew()) world[5] = float4(world[3].w, other ? 1.0 : 0.0, 0.0, 0.0);
    if (world[0].w > 0.0) world[0].w = 2.0;
}
#endif

#ifdef W_PARTS
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void parts(uint3 at : SV_DispatchThreadID) {
    uint k;
    uint2 t[4];
    float near_by = 0, sky = 0;
    for (k = 0; k < 4; k++) {
        uint i = (at.y * 2 + k / 2) * WX + at.x * 2 + k % 2;
        t[k] = uint2(NEW + 3 * i, i);
        if (world[t[k].x].w > 0.0) {
            float3 n = world[t[k].x + 2].xyz;
            if (dot(n, n) < 0.5) sky += 1.0; else near_by += 1.0;
        }
    }
    // Sky or surfaces, whichever it is more of (their mean is neither).
    float4 a = 0, b = 0;
    float3 n = 0;
    float share = 0;
    for (k = 0; k < 4; k++) {
        float4 pa = world[t[k].x];
        float3 pn = world[t[k].x + 2].xyz;
        if (pa.w <= 0.0 || (dot(pn, pn) < 0.5) != (sky > near_by)) continue;
        float4 pb = world[t[k].x + 1];
        float w = solid(t[k].y);
        float counts = kept_of(pb.w);
        a += float4(pa.xyz * w, pa.w * counts);
        b.rgb += pb.rgb * w * counts;
        b.w += w * counts;
        n += pn * w;
        share += w;
    }
    uint to = PARTS + 3 * (at.y * AX + at.x);
    world[to] = share > 0.0 ? float4(a.xyz / share, a.w) : 0.0;
    world[to + 1] = float4(b.rgb / max(b.w, 1e-9), 0.0);
    world[to + 2] = float4(n / max(length(n), 1e-6), 0.0);
}
#endif

#ifdef W_GATHER
// How much of the way to a surface (`far` away along `dir`) is seen to be
// free: places along it that lie behind what the map shows there are not.
float free_way(float3 from, float3 dir, float far) {
    float vis = 1.0;
    const float4 parts_of = float4(0.2, 0.4, 0.65, 0.9) * far;
    const float4 metres = min(parts_of, float4(0.6, 2.0, 6.0, 20.0));
    for (uint k = 0; k < 4; k++) {
        float3 s = from + dir * metres[k];
        float l = length(s);
        float first = world[NEW + 3 * place_of(s) + 2].w;
        float slack = 0.1 + 0.08 * l;
        if (first > 0.0) vis *= saturate(2.0 - (l - first) / slack);
        if (vis <= 0.0) break;
    }
    return vis;
}
[RootSignature(RS)]
[numthreads(16, 2, 1)]
void gather_world(uint3 at : SV_DispatchThreadID) {
    float2 size = float2(width, height);
    float3 v = seen(int2((float2(at.xy) + 0.5) * size / float2(PX, PY)), size);
    float3 p = eye + v.x * right + v.y * up + v.z * fwd;
    float3 from = p - world[4].xyz;
    float r2 = 0.25 + 0.0025 * v.z * v.z;
    // A little of the mean, for a point that is known to see nothing.
    float whole = 0.15;
    float3 mean = cells[CELLS].rgb;
    float3 toward = 0, light = whole * mean, red = 0, green = 0, blue = 0;
    // (Nothing of the world known yet, or the sky: the mean.)
    if (world[0].w > 0.0 && v.z < 999.0) {
        for (uint i = 0; i < AX * AX; i++) {
            float4 c = world[PARTS + 3 * i];
            if (c.w <= 0.0) continue;
            float3 n = world[PARTS + 3 * i + 2].xyz;
            float3 d = c.xyz - p;
            float dd = dot(d, d);
            float far = sqrt(dd);
            float3 dir = d / max(far, 1e-3);
            float facing = dot(n, n) < 0.5 ? 1.0 : saturate(-dot(n, dir));
            float w = min(c.w * facing / (dd + r2), 6.0);
            // (What covers less than that is not worth the way to it.)
            if (w < 2e-4) continue;
            w *= free_way(from, dir, far);
            if (w <= 0.0) continue;
            dir = d / sqrt(dd + 0.25 * r2);
            float3 L = world[PARTS + 3 * i + 1].rgb;
            whole += w;
            toward += w * dir;
            light += w * L;
            red += w * L.r * dir;
            green += w * L.g * dir;
            blue += w * L.b * dir;
        }
    }
    light /= whole;
    toward /= whole;
    uint at0 = (at.y * PX + at.x) * 3;
    points[at0] = float4(red / whole - light.r * toward, light.r);
    points[at0 + 1] = float4(green / whole - light.g * toward, light.g);
    points[at0 + 2] = float4(blue / whole - light.b * toward, light.b);
}
#endif
"#;

/// The passes and what they keep.
pub(super) struct World {
    pub(super) keep: ID3D12PipelineState,
    pub(super) place: ID3D12PipelineState,
    pub(super) sort: ID3D12PipelineState,
    pub(super) inject: ID3D12PipelineState,
    pub(super) settle: ID3D12PipelineState,
    pub(super) mean: ID3D12PipelineState,
    pub(super) parts: ID3D12PipelineState,
    pub(super) gather: ID3D12PipelineState,
    pub(super) kept: ID3D12Resource,
}

impl World {
    pub(super) fn make(
        mut pipeline: impl FnMut(&str, windows::core::PCSTR) -> windows::core::Result<ID3D12PipelineState>,
        buffer: Option<ID3D12Resource>,
    ) -> windows::core::Result<Self> {
        Ok(World {
            keep: pipeline("KEEP\n#define WORLD_KEEP", s!("keep"))?,
            place: pipeline("W_PLACE", s!("place_world"))?,
            sort: pipeline("W_SORT", s!("sort"))?,
            inject: pipeline("W_INJECT", s!("inject"))?,
            settle: pipeline("W_SETTLE", s!("settle"))?,
            mean: pipeline("W_SETTLE", s!("mean_world"))?,
            parts: pipeline("W_PARTS", s!("parts"))?,
            gather: pipeline("W_GATHER", s!("gather_world"))?,
            kept: buffer.ok_or_else(windows::core::Error::empty)?,
        })
    }
}

/// The eye: where it is and how it stands (unit vectors), the tangent of half
/// the vertical field of view, and the near plane's distance, in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Camera {
    pub(super) eye: [f32; 3],
    pub(super) right: [f32; 3],
    pub(super) up: [f32; 3],
    pub(super) forward: [f32; 3],
    pub(super) tan_y: f32,
    pub(super) near: f32,
    /// Its place is not known, only how it stands (the matrix is of a world
    /// about the eye).
    pub(super) turned_only: bool,
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

impl Camera {
    /// The camera a picture is taken with, if `m` is the view-projection
    /// matrix of one `aspect` wide to its height: `columns`, the clip
    /// coordinate k of a place is `m[k]x + m[4+k]y + m[8+k]z + m[12+k]` (as
    /// the title's vertex programs have it, Mandy's docs/first_light.md);
    /// else `m[4k]x + m[4k+1]y + m[4k+2]z + m[4k+3]`.
    ///
    /// What such a matrix must be: `w` the distance along a unit vector (the
    /// way it looks); `x` and `y` along two vectors at right angles to it and
    /// to one another (but for a jitter of a few pixels), as long as the
    /// picture's sides are short; `z` a constant, the near plane's distance
    /// (the depth is inverted), and next to nothing along the view. Eleven
    /// conditions: other numbers do not meet them by chance.
    pub(super) fn of(m: &[f32; 16], columns: bool, aspect: f32) -> Option<Self> {
        if !m.iter().all(|v| v.is_finite()) {
            return None;
        }
        let row = |k: usize| -> ([f64; 3], f64) {
            let at = |i: usize| f64::from(if columns { m[4 * i + k] } else { m[4 * k + i] });
            ([at(0), at(1), at(2)], at(3))
        };
        let (x, y, z, w) = (row(0), row(1), row(2), row(3));
        if (dot(w.0, w.0) - 1.0).abs() > 2e-3 {
            return None;
        }
        // Along the view: the jitter.
        let across = |v: [f64; 3]| {
            let along = dot(v, w.0);
            let rest = [0, 1, 2].map(|i| v[i] - along * w.0[i]);
            let length = dot(rest, rest).sqrt();
            (along, rest.map(|c| c / length.max(1e-12)), length)
        };
        let (jitter_x, right, wide) = across(x.0);
        let (jitter_y, up, high) = across(y.0);
        if !(0.3..20.0).contains(&high)
            || (high / wide / f64::from(aspect) - 1.0).abs() > 0.03
            || jitter_x.abs() > 0.02
            || jitter_y.abs() > 0.02
            || dot(right, up).abs() > 2e-3
        {
            return None;
        }
        // Depth: near over distance, with the far plane's part.
        let along = dot(z.0, w.0);
        let rest = [0, 1, 2].map(|i| z.0[i] - along * w.0[i]);
        let near = z.1 - along * w.1;
        if dot(rest, rest).sqrt() > 1e-3 || along.abs() > 0.02 || !(0.005..3.0).contains(&near) {
            return None;
        }
        // Where x, y and w are nought.
        let eye = {
            let (a, b, c) = (w.1, (x.1 - jitter_x * w.1) / wide, (y.1 - jitter_y * w.1) / high);
            [0, 1, 2].map(|i| -(a * w.0[i] + b * right[i] + c * up[i]))
        };
        let single = |v: [f64; 3]| v.map(|c| c as f32);
        Some(Camera {
            eye: single(eye),
            right: single(right),
            up: single(up),
            forward: single(w.0),
            tan_y: (1.0 / high) as f32,
            near: near as f32,
            turned_only: dot(eye, eye) < 1e-4,
        })
    }

    /// A projection alone, or a light's: it stands along the axes.
    fn square(&self) -> bool {
        [self.right, self.up, self.forward].iter().all(|v| v.iter().filter(|c| c.abs() > 1e-5).count() == 1)
    }

    /// A mirror's or water's: as one turns left, it turns right.
    fn mirrored(&self) -> bool {
        let v = |a: [f32; 3]| a.map(f64::from);
        let (r, u) = (v(self.right), v(self.up));
        let across = [r[1] * u[2] - r[2] * u[1], r[2] * u[0] - r[0] * u[2], r[0] * u[1] - r[1] * u[0]];
        dot(across, v(self.forward)) > 0.0
    }

    /// Whether the two are the same but for a jitter.
    fn same(&self, other: &Self) -> bool {
        let near = |a: [f32; 3], b: [f32; 3], by: f32| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= by);
        near(self.eye, other.eye, 2e-3) && near(self.forward, other.forward, 2e-5) && near(self.right, other.right, 2e-5)
    }
}

/// A matrix's place: which of the program's constant buffers, how far in, and
/// which way it lies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Spot {
    buffer: usize,
    at: usize,
    columns: bool,
}

/// How much of a constant buffer is looked through.
const LOOKED: usize = 16384;

/// Every matrix in `bytes` that is a camera's.
fn cameras(buffer: usize, bytes: &[u8], aspect: f32) -> Vec<(Spot, Camera)> {
    let floats: Vec<f32> =
        bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    // (Few numbers get past the length of `w`.)
    let unit = |at: usize, columns: bool| {
        let w = if columns { [at + 3, at + 7, at + 11] } else { [at + 12, at + 13, at + 14] };
        (w.iter().map(|&i| floats[i] * floats[i]).sum::<f32>() - 1.0).abs() < 4e-3
    };
    (0..floats.len().saturating_sub(15))
        .step_by(4)
        .flat_map(|at| [(at, true), (at, false)])
        .filter(|&(at, columns)| unit(at, columns))
        .filter_map(|(at, columns)| {
            let m: &[f32; 16] = floats[at..at + 16].try_into().ok()?;
            Some((Spot { buffer, at: at * 4, columns }, Camera::of(m, columns, aspect)?))
        })
        .filter(|(_, c)| !c.square())
        .collect()
}

/// Looks for the camera in a program's constants, frame after frame: a place
/// is settled on once the camera has moved a few times, since the frame
/// before's matrix lies there too.
#[derive(Default)]
struct Search {
    /// What was found the frame before.
    last: Vec<(Spot, Camera)>,
    /// Places that held what another held the frame before.
    late: Vec<Spot>,
    /// Frames the camera was seen to move in.
    moved: u32,
    settled: Option<Spot>,
    /// Looks that found nothing.
    missed: u32,
    /// Looks in a row that found none at the place settled on.
    gone: u32,
    /// The camera moved between the last two looks.
    moving: bool,
    looks: u32,
}

impl Search {
    /// Frames the camera moves in before a place is settled on.
    const MOVES: u32 = 8;
    /// Looks that find none at the place settled on before another is looked
    /// for: two programs of one role, whose constants differ, may take turns.
    const GONE: u32 = 16;

    /// The camera of this frame; `read(buffer, offset, bytes)` reads the
    /// program's constants.
    fn look(
        &mut self,
        buffers: &[usize],
        aspect: f32,
        read: impl Fn(usize, usize, &mut [u8]) -> bool,
    ) -> Option<Camera> {
        if let Some(spot) = self.settled {
            let mut bytes = [0u8; 64];
            if buffers.get(spot.buffer).is_some_and(|&len| spot.at + 64 <= len) && read(spot.buffer, spot.at, &mut bytes) {
                let m = std::array::from_fn(|i| f32::from_le_bytes([0, 1, 2, 3].map(|k| bytes[4 * i + k])));
                if let Some(camera) = Camera::of(&m, spot.columns, aspect) {
                    self.gone = 0;
                    return Some(camera);
                }
            }
            self.gone += 1;
            if self.gone < Self::GONE {
                return None;
            }
            *self = Self::default();
        }
        // Not there for long: now and then only.
        self.missed += 1;
        if self.missed > 120 && !self.missed.is_multiple_of(120) {
            return None;
        }
        // While the camera stands still the places known are looked at alone,
        // but for now and then.
        self.looks += 1;
        let mut found = Vec::new();
        if !self.moving && !self.looks.is_multiple_of(32) {
            let mut bytes = [0u8; 64];
            for (spot, _) in &self.last {
                if buffers.get(spot.buffer).is_some_and(|&len| spot.at + 64 <= len) && read(spot.buffer, spot.at, &mut bytes) {
                    found.extend(
                        cameras(spot.buffer, &bytes, aspect)
                            .into_iter()
                            .filter(|(s, _)| s.columns == spot.columns)
                            .map(|(_, camera)| (*spot, camera)),
                    );
                }
            }
        }
        if found.is_empty() {
            for (buffer, &len) in buffers.iter().enumerate() {
                let mut bytes = vec![0u8; len.min(LOOKED) & !15];
                if read(buffer, 0, &mut bytes) {
                    found.extend(cameras(buffer, &bytes, aspect));
                }
            }
        }
        // (What was found last stays: another program of the role may be next.)
        if found.is_empty() {
            return None;
        }
        let before = |spot: &Spot| self.last.iter().find(|(s, _)| s == spot).map(|(_, c)| *c);
        let mut moved = false;
        for (spot, camera) in &found {
            let Some(was) = before(spot) else { continue };
            if camera.same(&was) {
                continue;
            }
            moved = true;
            if self.last.iter().any(|(s, c)| s != spot && c.same(camera)) && !self.late.contains(spot) {
                self.late.push(*spot);
            }
        }
        self.moved += u32::from(moved);
        self.moving = moved;
        // One that is no mirror's and whose place is known first; then the
        // first there is.
        let pick = found
            .iter()
            .filter(|(s, _)| !self.late.contains(s))
            .min_by_key(|(s, c)| (c.mirrored(), c.turned_only, s.buffer, s.at))
            .or_else(|| found.first())
            .copied();
        self.last = found;
        let (spot, camera) = pick?;
        self.missed = 0;
        if self.moved >= Self::MOVES {
            tracing::info!(?spot, ?camera, late = self.late.len(), "the camera's place in the title's constants (VICTORY_AMBIENT_WORLD)");
            self.settled = Some(spot);
        }
        Some(camera)
    }
}

/// The camera of the frame `seen`, and the searches, one for each program
/// followed.
#[derive(Default)]
struct Eye {
    searches: Vec<(super::Role, Search)>,
    camera: Option<(u64, Camera)>,
    said: u32,
}

static EYE: Mutex<Option<Eye>> = Mutex::new(None);

/// Whether a program of `role` is to be looked through now.
pub(crate) fn wanted(role: super::Role) -> bool {
    use super::Role;
    if squash().is_none() || !matches!(role, Role::Resolve | Role::Radiance | Role::Miss | Role::Reflect) {
        return false;
    }
    let frame = crate::frame::current();
    let eye = EYE.lock().unwrap_or_else(|e| e.into_inner());
    role == Role::Resolve || !eye.as_ref().and_then(|e| e.camera).is_some_and(|(at, _)| at == frame)
}

/// Looks for the camera in the constants of a program followed: `buffers`,
/// the address and size of each of its constant buffers, for a picture
/// `size` big. The diffuse resolve's own constants are asked first; another
/// program's serve while the resolve's hold none.
pub(crate) fn look(role: super::Role, buffers: &[(u64, u32)], size: [u32; 2]) {
    if !wanted(role) || size.contains(&0) {
        return;
    }
    let frame = crate::frame::current();
    let mut eye = EYE.lock().unwrap_or_else(|e| e.into_inner());
    let eye = eye.get_or_insert_default();
    let at = eye.searches.iter().position(|(r, _)| *r == role).unwrap_or_else(|| {
        eye.searches.push((role, Search::default()));
        eye.searches.len() - 1
    });
    let sizes: Vec<usize> = buffers.iter().map(|(_, len)| *len as usize).collect();
    let found = eye.searches[at].1.look(&sizes, size[0] as f32 / size[1] as f32, |buffer, at, bytes| {
        crate::host::read((buffers[buffer].0 + at as u64) as *const u8, bytes.as_mut_ptr(), bytes.len())
    });
    if let Some(camera) = found {
        if eye.camera.is_none() {
            tracing::info!(?role, ?camera, "the camera is in the title's constants: the light around it is kept (VICTORY_AMBIENT_WORLD)");
        }
        eye.camera = Some((frame, camera));
    } else if eye.said < 4 && eye.searches[at].1.missed == 121 {
        eye.said += 1;
        tracing::warn!(
            ?role,
            buffers = ?sizes,
            "no camera in this program's constants: while no other program followed has one, the light around is what the picture shows"
        );
    }
}

/// This frame's camera, or the last one's.
pub(super) fn camera() -> Option<Camera> {
    let frame = crate::frame::current();
    let eye = EYE.lock().unwrap_or_else(|e| e.into_inner());
    eye.as_ref()?.camera.filter(|(at, _)| frame.saturating_sub(*at) <= 2).map(|(_, c)| c)
}

/// Seconds since the keep before, for the shares that go by the clock.
pub(super) fn since_last(now_ms: u64) -> f32 {
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let was = LAST.swap(now_ms, std::sync::atomic::Ordering::Relaxed);
    (now_ms.saturating_sub(was) as f32 / 1000.0).clamp(0.001, 0.5)
}

/// Fills in the passes' words after the stand-in's own thirteen: the share of
/// the mean in what a pixel takes (13), and what these passes read.
pub(super) fn words(words: &mut [u32; WORDS], squash: f32, camera: Option<Camera>, now_ms: u64, since: f32, forget: bool) {
    let share = |seconds: f32| 1.0 - (-since / seconds).exp();
    let eye = camera.unwrap_or(Camera {
        eye: [0.0; 3],
        right: [1.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        forward: [0.0, 0.0, 1.0],
        tan_y: f32::from_bits(words[5]),
        near: f32::from_bits(words[4]),
        turned_only: false,
    });
    let mut put = |at: usize, v: &[f32]| {
        for (to, v) in words[at..].iter_mut().zip(v) {
            *to = v.to_bits();
        }
    };
    put(4, &[eye.near, eye.tan_y]);
    put(8, &[share(0.4)]);
    put(13, &[0.0, (now_ms % 4_000_000_000) as f32 / 1000.0]);
    // What stood about an eye whose place is not known is soon elsewhere.
    put(16, &[eye.eye[0], eye.eye[1], eye.eye[2], squash]);
    put(20, &[eye.right[0], eye.right[1], eye.right[2], if eye.turned_only { 4.0 } else { 20.0 }]);
    put(24, &[eye.up[0], eye.up[1], eye.up[2], share(0.15)]);
    put(28, &eye.forward);
    words[15] = u32::from(camera.is_some()) | u32::from(forget) << 1;
}

#[cfg(test)]
mod tests;
