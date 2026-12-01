//! The console's sampler description as the host's.
//!
//! Forced by the title: it makes its samplers with the console's own call
//! (device method 0x1e8, 27 words), which names the hardware's filters per
//! axis. Which word is what was established by `victory-gpu/src/sampler.rs`:
//! flags, magnification, minification, mip and depth filters, filter mode,
//! three address modes, minimum and maximum LOD, LOD bias, secondary bias,
//! anisotropy, its bias and threshold, comparison, border colour, then
//! tuning words.

/// A sampler description as PC's structure in words (`D3D12_SAMPLER_DESC`):
/// filter, three address modes, LOD bias, anisotropy, comparison, four of
/// border, minimum and maximum LOD.
pub type HostSampler = [u32; 13];

const NEVER: u32 = 1;
const CLAMP: u32 = 3;

/// A LOD bound the host takes.
fn lod(value: f32, fallback: f32) -> f32 {
    if value.is_nan() { fallback } else { value.clamp(f32::MIN, f32::MAX) }
}

/// The host's sampler for the console's `words`. `aniso_point_mip`: the
/// host filters anisotropically with point mips (else with linear ones).
pub fn console(words: &[u32; 27], aniso_point_mip: bool) -> HostSampler {
    let float = |i: usize| f32::from_bits(words[i]);
    let (mag, min, mip, mode, compare) = (words[1], words[2], words[3], words[5], words[16]);
    // Point 0, linear 1, anisotropic point 2, anisotropic linear 3.
    let linear = |filter: u32| u32::from(filter == 1 || filter == 3);
    let anisotropic = mag >= 2 || min >= 2;
    // The console compares when the instruction says so; the host needs a
    // comparison sampler for it. One given a real test is one.
    let compares = (2..=7).contains(&compare);
    let reduction = match mode {
        1 => 2,
        2 => 3,
        _ => u32::from(compares),
    };
    let filter = if anisotropic {
        0x54 | u32::from(mip == 2 || !aniso_point_mip)
    } else {
        linear(min) << 4 | linear(mag) << 2 | u32::from(mip == 2)
    };
    let min_lod = lod(float(9), 0.0);
    // Without a mip filter the console stays on the first level.
    let max_lod = if mip == 0 { min_lod } else { lod(float(10), min_lod).max(min_lod) };
    let bias = if float(11).is_nan() { 0.0 } else { float(11).clamp(-16.0, 15.99) };
    let address = |i: usize| if (1..=5).contains(&words[i]) { words[i] } else { CLAMP };
    [
        reduction << 7 | filter,
        address(6),
        address(7),
        address(8),
        bias.to_bits(),
        if anisotropic { words[13].clamp(1, 16) } else { 1 },
        if reduction == 1 { compare } else { NEVER },
        words[17],
        words[18],
        words[19],
        words[20],
        min_lod.to_bits(),
        max_lod.to_bits(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words() -> [u32; 27] {
        let mut w = [0u32; 27];
        (w[1], w[2], w[3]) = (1, 0, 2);
        w[6..9].copy_from_slice(&[3, 1, 9]);
        w[10] = 1000.0f32.to_bits();
        w
    }

    /// The cases of `victory-gpu`'s own sampler test.
    #[test]
    fn filters_addresses_and_comparison_decode() {
        let mut w = words();
        let host = console(&w, true);
        assert_eq!(host[0], 0x5, "min point, mag and mip linear");
        assert_eq!(host[1..4], [3, 1, 3], "an address mode the host lacks clamps");
        assert_eq!(f32::from_bits(host[12]), 1000.0);
        w[16] = 4;
        assert_eq!((console(&w, true)[0], console(&w, true)[6]), (0x85, 4));
        w[16] = 1;
        assert_eq!(console(&w, true)[0], 0x5);
    }

    #[test]
    fn anisotropic_point_mips_where_the_host_has_them() {
        let mut w = words();
        (w[1], w[2], w[13]) = (3, 3, 8);
        for (mip, supported, filter) in [(1, true, 0x54), (1, false, 0x55), (2, true, 0x55), (0, true, 0x54)] {
            w[3] = mip;
            let host = console(&w, supported);
            assert_eq!((host[0], host[5]), (filter, 8), "mip {mip}, supported {supported}");
        }
        w[5] = 2;
        assert_eq!(console(&w, true)[0], 0x1d4, "maximum reduction");
    }

    #[test]
    fn without_a_mip_filter_the_first_level_stays() {
        let mut w = words();
        (w[3], w[9]) = (0, 2.0f32.to_bits());
        let host = console(&w, true);
        assert_eq!((f32::from_bits(host[11]), f32::from_bits(host[12])), (2.0, 2.0));
        w[9] = f32::NAN.to_bits();
        assert_eq!(f32::from_bits(console(&w, true)[11]), 0.0);
    }
}
