//! Whether the title makes the pipelines it asked device methods 0x1c8 and
//! 0x218 for another way when it is refused (`VICTORY_PREBUILT_CHECK=1`; off
//! by default: every container is then parsed as it comes).
//!
//! Both methods take programs compiled already (their layouts below; the
//! field order is `D3D12XBOX_DESERIALIZE_*_PIPELINE_STATE`'s, as Hydra's
//! `pipeline.rs` has it), without the container whose names and hashes the
//! rest of the layer goes by. The code of each is kept as a hash; a container
//! the title hands over later with the same code is the same program. If all
//! of them come, nothing is missing without the two methods.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

/// Words of the descriptions: root signature, packet and its size, metadata
/// and its size, then per stage code, its size, metadata, its size. Compute
/// has one stage, graphics seven (pixel, vertex, geometry, export, hull,
/// local, fetch).
pub(crate) const COMPUTE_WORDS: usize = 9;
pub(crate) const GRAPHICS_WORDS: usize = 33;

/// The most code bytes taken for a program.
const MOST: u64 = 8 << 20;

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_PREBUILT_CHECK").is_some_and(|v| v == "1"))
}

/// Where the code of each stage of a description lies and how long it is.
pub(crate) fn stages(words: &[u64]) -> Vec<(u64, usize)> {
    let stages = words.get(5..).unwrap_or_default().chunks_exact(4);
    stages.filter(|s| s[0] != 0 && s[1] != 0 && s[1] <= MOST).map(|s| (s[0], s[1] as usize)).collect()
}

/// The programs asked for (`[0]` compute, `[1]` a graphics stage), the code
/// of every container, and the pipelines asked for, each by its stages' code
/// and bytes.
#[derive(Default)]
struct Programs {
    asked: [HashSet<[u8; 16]>; 2],
    came: HashSet<[u8; 16]>,
    pipelines: HashSet<Vec<([u8; 16], u32)>>,
}

impl Programs {
    /// Of compute and graphics programs asked for: how many, and how many of
    /// them came in a container.
    fn counts(&self) -> [(usize, usize); 2] {
        self.asked.each_ref().map(|a| (a.len(), a.iter().filter(|h| self.came.contains(*h)).count()))
    }

    /// The pipelines with a stage no container brought: how many, and the
    /// first `most` of them by their stages (the ones that did not come marked).
    fn missing(&self, most: usize) -> (usize, Vec<String>) {
        let mut all: Vec<_> = self.pipelines.iter().filter(|p| p.iter().any(|s| !self.came.contains(&s.0))).collect();
        all.sort_unstable();
        let one = |p: &&Vec<([u8; 16], u32)>| {
            let stage = |&(hash, bytes): &([u8; 16], u32)| {
                let hex: String = hash[..8].iter().map(|b| format!("{b:02x}")).collect();
                format!("{hex} {bytes:#x}{}", if self.came.contains(&hash) { "" } else { " !" })
            };
            p.iter().map(stage).collect::<Vec<_>>().join(" + ")
        };
        (all.len(), all.iter().take(most).map(one).collect())
    }
}

static PROGRAMS: Mutex<Option<Programs>> = Mutex::new(None);

/// A program's code up to its last `s_endpgm`: behind it lies padding that
/// the two ways do not share.
fn code_hash(code: &[u8]) -> Option<[u8; 16]> {
    const END: [u8; 4] = [0, 0, 0x81, 0xbf];
    let end = code.chunks_exact(4).rposition(|w| w == END)?;
    blake3::hash(&code[..4 * (end + 1)]).as_bytes()[..16].try_into().ok()
}

/// The title asked for a pipeline of stages with this code.
pub(crate) fn asked(compute: bool, codes: &[Vec<u8>]) {
    let stages: Vec<_> = codes.iter().filter_map(|code| Some((code_hash(code)?, code.len() as u32))).collect();
    let mut all = PROGRAMS.lock().unwrap_or_else(|e| e.into_inner());
    let all = all.get_or_insert_default();
    all.asked[usize::from(!compute)].extend(stages.iter().map(|s| s.0));
    all.pipelines.insert(stages);
}

/// The title handed a container over.
pub(super) fn came(container: &[u8]) {
    use victory_shader::{Container, FourCC};
    let Ok(c) = Container::parse(container) else { return };
    let Some(part) = c.part(FourCC::DXIL).or(c.part(FourCC::ACCC)) else { return };
    let Ok(programs) = victory_shader::native_programs(part.data) else { return };
    let mut all = PROGRAMS.lock().unwrap_or_else(|e| e.into_inner());
    all.get_or_insert_default().came.extend(programs.iter().filter_map(|p| code_hash(&p.code)));
}

/// The line with the frame rate's.
pub(crate) fn line() {
    if !on() {
        return;
    }
    let counts = PROGRAMS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|p| (p.counts(), p.came.len()));
    if let Some(([compute, graphics], came)) = counts {
        tracing::info!(
            "programs of the pipelines asked of device methods that are not written (VICTORY_PREBUILT_CHECK=1), distinct: {} compute, {} of them \
             came in a container too; {} graphics stages, {} of them came; {came} programs in containers so far",
            compute.0,
            compute.1,
            graphics.0,
            graphics.1
        );
    }
    // Once, three minutes on: the pipelines it goes without (the title makes
    // its own in its first seconds).
    static BEGAN: OnceLock<std::time::Instant> = OnceLock::new();
    static SAID: std::sync::Once = std::sync::Once::new();
    if BEGAN.get_or_init(std::time::Instant::now).elapsed().as_secs() >= 180 {
        SAID.call_once(|| {
            let missing = PROGRAMS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|p| (p.missing(200), p.pipelines.len()));
            if let Some(((n, named), of)) = missing {
                tracing::info!("of {of} pipelines asked of those methods, {n} have a program no container brought (marked !): {}", named.join("; "));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The descriptions as the run of 2026-11-29 logged them.
    #[test]
    fn the_stages_of_a_description_are_found() {
        let compute = [0x2263bdf2510, 0xd04d4a920, 0x1c, 0xd04d4a93c, 0x14, 0xd49420000, 0x180, 0xd04d4a950, 0x118];
        assert_eq!(compute.len(), COMPUTE_WORDS);
        assert_eq!(stages(&compute), [(0xd49420000, 0x180)]);
        let mut graphics = [0u64; GRAPHICS_WORDS];
        graphics[..13].copy_from_slice(&[
            0x2263bdf24e0, 0xd04d4e854, 0x184, 0xd04d4e9d8, 0xbc, 0xd49427300, 0x200, 0xd04d4ea94, 0xd0, 0xd49427500, 0x200, 0xd04d4eb64, 0xb0,
        ]);
        assert_eq!(stages(&graphics), [(0xd49427300, 0x200), (0xd49427500, 0x200)]);
        graphics[6] = u64::MAX;
        assert_eq!(stages(&graphics), [(0xd49427500, 0x200)]);
        assert_eq!(stages(&[]), []);
    }

    #[test]
    fn a_program_is_the_same_without_its_padding() {
        let end = 0xbf81_0000u32.to_le_bytes();
        let code = [[1, 2, 3, 4], end].concat();
        let padded = [code.clone(), vec![0; 64]].concat();
        assert_eq!(code_hash(&code), code_hash(&padded));
        assert_ne!(code_hash(&code), code_hash(&[[1, 2, 3, 5], end].concat()));
        assert_eq!(code_hash(&[0; 16]), None);
        let mut all = Programs::default();
        all.asked[0].extend([code_hash(&code).unwrap(), [7; 16]]);
        assert_eq!(all.counts(), [(2, 0), (0, 0)]);
        all.came.extend(code_hash(&padded));
        assert_eq!(all.counts(), [(2, 1), (0, 0)]);
        // A pipeline is named when one of its stages came in no container.
        let there = (code_hash(&code).unwrap(), 8);
        all.pipelines.extend([vec![there], vec![there, ([7; 16], 0x40)]]);
        let (n, named) = all.missing(8);
        assert_eq!((n, named.len()), (1, 1));
        assert!(named[0].ends_with(" + 0707070707070707 0x40 !"), "{}", named[0]);
        assert!(!named[0].contains("0x8 !"));
    }
}
