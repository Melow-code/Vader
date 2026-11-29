//! Review of 0e80a485: the one layout with pipe and bank XOR.
use super::*;

fn desc(width: u32, height: u32, depth: u32, mips: u32, bytes: u32, samples: u32, swizzle: Swizzle) -> Desc {
    Desc { dimension: Dimension::Tex2d, width, height, depth, mips, element_bytes: bytes, block: 1, samples, swizzle }
}

/// Every texel has a place of its own, the places fill the four blocks, and
/// the two consoles differ.
#[test]
fn the_two_equations_are_permutations() {
    let mut seen = Vec::new();
    for config in [PipeConfig::Pipes8Packers4, PipeConfig::Pipes32Packers8] {
        let mut layout = Layout::new(&desc(256, 256, 1, 1, 4, 1, Swizzle::SW_64KB_R_X)).unwrap();
        layout.configure_xor(config);
        assert!(layout.addressable());
        let mut taken = vec![false; 1 << 16];
        let mut places = Vec::new();
        for y in 0..256 {
            for x in 0..256 {
                let at = layout.offset(0, x, y, 0).unwrap() as usize;
                assert_eq!(at % 4, 0);
                assert_eq!(at >> 16, (y as usize / 128) * 2 + x as usize / 128, "block of ({x}, {y})");
                assert!(!std::mem::replace(&mut taken[at / 4], true), "({x}, {y}) shares a place");
                places.push(at);
            }
        }
        assert!(taken.iter().all(|t| *t));
        assert!(layout.offset(0, 256, 0, 0).is_err() && layout.offset(0, 0, 0, 1).is_err());
        seen.push(places);
    }
    assert_ne!(seen[0], seen[1]);
}

/// Buffers a byte too short are refused, not read past.
#[test]
fn short_buffers_are_refused() {
    let mut layout = Layout::new(&desc(256, 256, 1, 1, 4, 1, Swizzle::SW_64KB_R_X)).unwrap();
    layout.configure_xor(PipeConfig::Pipes8Packers4);
    let (mut tiled, linear) = (vec![0u8; 256 << 10], vec![1u8; 256 << 10]);
    assert!(layout.tile(&mut tiled, 0, 0, &linear, 1024, 256 << 10).is_ok());
    assert!(layout.tile(&mut tiled[1..], 0, 0, &linear, 1024, 256 << 10).is_err());
    assert!(layout.tile(&mut tiled, 0, 0, &linear[1..], 1024, 256 << 10).is_err());
    assert!(layout.tile(&mut tiled, 0, 0, &linear, 1023, 256 << 10).is_err());
}
