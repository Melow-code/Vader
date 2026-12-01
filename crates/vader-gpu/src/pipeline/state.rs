//! The title's fixed pipeline state as the host takes it.
//!
//! Forced by the title: its streams carry PC's structures, but for a
//! console. It blends on integer targets (the console ignores that; the
//! host refuses the pipeline), names console-only depth formats (118 to
//! 120), and has topology types PC lacks (19 rectangles, 32 quads:
//! `victory-gpu/src/pipeline/host.rs`). What a subobject leaves out takes
//! PC's defaults, which are restated here as words. All of it is plain
//! data, tested here; the host copies the words into its structures.

use super::stream::GraphicsState;

/// `D3D12_BLEND_DESC` in words: alpha to coverage, independent, then eight
/// targets of ten words.
pub const BLEND_WORDS: usize = 82;
/// `D3D12_RASTERIZER_DESC` in words.
pub const RASTERIZER_WORDS: usize = 11;
/// `D3D12_DEPTH_STENCIL_DESC` in words.
pub const DEPTH_WORDS: usize = 13;

/// The title's topology types for a pipeline.
pub const RECTANGLES: u32 = 19;
pub const QUADS: u32 = 32;
const TRIANGLES: u32 = 3;

/// A pipeline's fixed state in the host's terms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostState {
    pub blend: [u32; BLEND_WORDS],
    pub sample_mask: u32,
    pub rasterizer: [u32; RASTERIZER_WORDS],
    pub depth: [u32; DEPTH_WORDS],
    pub strip_cut: u32,
    /// PC's topology type (1 points to 4 patches); 0 when the title named
    /// none, and the draw decides.
    pub topology_type: u32,
    pub targets: Vec<u32>,
    pub depth_format: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StateError {
    #[error("{0} samples a pixel: multisampled targets are not written")]
    Samples(u32),
    #[error("the depth bounds test is on, which is not written")]
    DepthBounds,
    #[error("topology type {0} is neither PC's nor one of the console's two we know")]
    Topology(u32),
    #[error("the {what} description has {found} words, not {wanted}")]
    Size { what: &'static str, found: usize, wanted: usize },
}

/// Formats by their PC number: the console numbers its 16-bit depth with
/// stencil 118 to 120 (`victory-gpu`'s `pc_format`).
pub const fn pc_format(format: u32) -> u32 {
    match format {
        118 => 45,
        119 => 46,
        120 => 47,
        other => other,
    }
}

/// Integer target formats: the host does not blend into them.
const fn integer(format: u32) -> bool {
    matches!(
        format,
        3 | 4 | 7 | 8 | 12 | 14 | 17 | 18 | 25 | 30 | 32 | 36 | 38 | 42 | 43 | 50 | 52 | 57 | 59 | 62 | 64
    )
}

/// One target's default blend: off, one and zero, every channel written.
const TARGET: [u32; 10] = [0, 0, 2, 1, 1, 2, 1, 1, 4, 0xf];
const ENABLE: usize = 0;

/// PC's default blend, rasterizer and depth descriptions.
fn default_blend() -> [u32; BLEND_WORDS] {
    let mut words = [0; BLEND_WORDS];
    for target in words[2..].chunks_exact_mut(TARGET.len()) {
        target.copy_from_slice(&TARGET);
    }
    words
}
const DEFAULT_RASTERIZER: [u32; RASTERIZER_WORDS] = [3, 3, 0, 0, 0, 0, 1, 0, 0, 0, 0];
const DEFAULT_DEPTH: [u32; DEPTH_WORDS] = [1, 1, 2, 0, 0xffff, 1, 1, 1, 8, 1, 1, 1, 8];

/// `words` as an array of `N` words, or the default when the title gave
/// none.
fn taken<const N: usize>(what: &'static str, words: Option<&[u32]>, default: [u32; N]) -> Result<[u32; N], StateError> {
    match words {
        None => Ok(default),
        Some(words) => words.try_into().map_err(|_| StateError::Size { what, found: words.len(), wanted: N }),
    }
}

/// The title's blend, with blending off on integer targets. With one
/// description for every target, each target gets its own copy first, so
/// that the others keep theirs.
fn host_blend(mut blend: [u32; BLEND_WORDS], targets: &[u32]) -> [u32; BLEND_WORDS] {
    let at = |target: usize| 2 + target * TARGET.len();
    let independent = blend[1] != 0;
    let asked = |target: usize| blend[at(if independent { target } else { 0 }) + ENABLE] != 0;
    if !targets.iter().enumerate().any(|(i, &format)| integer(format) && asked(i)) {
        return blend;
    }
    if !independent {
        let first: [u32; 10] = blend[2..12].try_into().unwrap_or(TARGET);
        blend[1] = 1;
        for target in blend[2..].chunks_exact_mut(TARGET.len()) {
            target.copy_from_slice(&first);
        }
    }
    for (i, _) in targets.iter().enumerate().filter(|&(_, &format)| integer(format)) {
        blend[at(i) + ENABLE] = 0;
    }
    blend
}

/// The host's state for the title's, or why there is none.
pub fn host_state(state: &GraphicsState) -> Result<HostState, StateError> {
    if state.sample_count > 1 {
        return Err(StateError::Samples(state.sample_count));
    }
    // The form with depth bounds is one word longer.
    let depth = match state.depth_stencil.as_deref() {
        Some([plain @ .., bounds]) if plain.len() == DEPTH_WORDS => {
            if *bounds != 0 {
                return Err(StateError::DepthBounds);
            }
            Some(plain)
        }
        other => other,
    };
    let topology_type = match state.topology_type {
        RECTANGLES | QUADS => TRIANGLES,
        kind @ 0..=4 => kind,
        other => return Err(StateError::Topology(other)),
    };
    let targets: Vec<u32> = state.target_formats.iter().map(|&f| pc_format(f)).collect();
    Ok(HostState {
        blend: host_blend(taken("blend", state.blend.as_deref(), default_blend())?, &targets),
        sample_mask: state.sample_mask.unwrap_or(u32::MAX),
        rasterizer: taken("rasterizer", state.rasterizer.as_deref(), DEFAULT_RASTERIZER)?,
        depth: taken("depth", depth, DEFAULT_DEPTH)?,
        strip_cut: state.strip_cut,
        topology_type,
        targets,
        depth_format: pc_format(state.depth_format),
    })
}

impl HostState {
    /// Whether draws test or write depth or stencil.
    pub fn uses_depth(&self) -> bool {
        self.depth[0] != 0 || self.depth[3] != 0
    }

    /// In short, for the line of a pipeline's first bind.
    pub fn text(&self) -> String {
        let blend = &self.blend[2..12];
        format!(
            "targets {:?}, depth format {} (test {}, write {}, func {}), cull {}, blend {} src {} dst {} op {} mask {:#x}, \
             topology type {}",
            self.targets,
            self.depth_format,
            self.depth[0],
            self.depth[1],
            self.depth[2],
            self.rasterizer[1],
            blend[0],
            blend[2],
            blend[3],
            blend[4],
            blend[9] & 0xff,
            self.topology_type
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_stream_leaves_out_takes_pcs_defaults() {
        let host = host_state(&GraphicsState { target_formats: vec![28], ..GraphicsState::default() }).unwrap();
        assert_eq!(host.blend[..12], [0, 0, 0, 0, 2, 1, 1, 2, 1, 1, 4, 0xf]);
        assert_eq!(host.blend[72..], TARGET);
        assert_eq!(host.rasterizer, [3, 3, 0, 0, 0, 0, 1, 0, 0, 0, 0], "solid, cull back, depth clip on");
        assert_eq!((host.depth[0], host.depth[2], host.depth[8]), (1, 2, 8), "depth test less, stencil always");
        assert_eq!((host.sample_mask, host.topology_type, host.strip_cut), (u32::MAX, 0, 0));
        assert!(host.uses_depth());
    }

    #[test]
    fn the_consoles_topology_types_are_triangles_and_unknown_ones_are_named() {
        let of = |topology_type| host_state(&GraphicsState { topology_type, ..GraphicsState::default() });
        assert_eq!(of(RECTANGLES).unwrap().topology_type, 3);
        assert_eq!(of(QUADS).unwrap().topology_type, 3);
        assert_eq!(of(2).unwrap().topology_type, 2);
        assert_eq!(of(7), Err(StateError::Topology(7)));
    }

    #[test]
    fn blending_goes_off_on_integer_targets_only() {
        let mut blend = default_blend();
        blend[2] = 1;
        let state = GraphicsState {
            blend: Some(blend.to_vec()),
            target_formats: vec![28, 62, 10],
            ..GraphicsState::default()
        };
        let host = host_state(&state).unwrap();
        assert_eq!(host.blend[1], 1, "each target its own now");
        assert_eq!((host.blend[2], host.blend[12], host.blend[22]), (1, 0, 1));
        // No integer target: the title's description as it is.
        let plain = GraphicsState { target_formats: vec![28, 10], ..state };
        assert_eq!(host_state(&plain).unwrap().blend, blend);
    }

    #[test]
    fn both_depth_forms_are_read_and_depth_bounds_are_refused() {
        let mut depth = DEFAULT_DEPTH.to_vec();
        depth[2] = 7;
        let of = |depth: Vec<u32>| host_state(&GraphicsState { depth_stencil: Some(depth), ..GraphicsState::default() });
        assert_eq!(of(depth.clone()).unwrap().depth[2], 7);
        depth.push(0);
        assert_eq!(of(depth.clone()).unwrap().depth[2], 7);
        depth[13] = 1;
        assert_eq!(of(depth), Err(StateError::DepthBounds));
        assert!(matches!(of(vec![0; 4]), Err(StateError::Size { found: 4, .. })));
    }

    #[test]
    fn samples_and_console_formats() {
        assert_eq!(host_state(&GraphicsState { sample_count: 4, ..GraphicsState::default() }), Err(StateError::Samples(4)));
        let state = GraphicsState { depth_format: 118, sample_count: 1, ..GraphicsState::default() };
        assert_eq!(host_state(&state).unwrap().depth_format, 45);
    }
}
