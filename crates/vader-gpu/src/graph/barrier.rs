//! Which state each texture must be in for a command, and what it takes to
//! get there.
//!
//! Forced by the host: its textures are in one state at a time, and the
//! title's own barriers name console states, which are looser. The host
//! derives the state from what a command does with a texture, which the
//! typed command says. One queue runs everything in order, so the state a
//! texture was left in is the state it is in, across submissions.
//!
//! A change is made for one of these reasons, and no other; there is no
//! barrier over everything:
//!
//! * a texture becomes a target, a depth target, a copy's source or end,
//!   is read by shaders, or is shown: the host wants it in that state;
//! * a shader wrote a texture or buffer and another command reads or
//!   writes it through shaders: the writes must land first
//!   ([`Change::Unordered`]).
//!
//! A command that wants one texture in two states (reads the target it
//! draws into) is refused by name: the console allows it, the host has no
//! state for it.

/// What a command does with a texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Need {
    Target,
    Depth,
    /// Read by any shader stage.
    Read,
    /// Read or written through unordered access.
    Unordered,
    CopySource,
    CopyDest,
    Present,
}

impl Need {
    /// The host's state (`D3D12_RESOURCE_STATES`).
    pub const fn state(self) -> u32 {
        match self {
            Need::Target => 0x4,
            Need::Depth => 0x10,
            Need::Read => 0x40 | 0x80,
            Need::Unordered => 0x8,
            Need::CopySource => 0x800,
            Need::CopyDest => 0x400,
            Need::Present => 0,
        }
    }
}

/// What to do to a texture in front of a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Transition { from: Need, to: Need },
    /// Shader writes of earlier commands land.
    Unordered,
}

/// The change from `now` to `wanted`, if there is one to make.
pub fn change(now: Need, wanted: Need) -> Option<Change> {
    match (now, wanted) {
        (Need::Unordered, Need::Unordered) => Some(Change::Unordered),
        (from, to) if from == to => None,
        (from, to) => Some(Change::Transition { from, to }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("one command uses a texture as {first:?} and as {second:?}")]
pub struct Conflict {
    pub first: Need,
    pub second: Need,
}

/// One use of each texture named in `uses` (by any identity), in the order
/// first named; a texture wanted in two states is a conflict.
pub fn joined<T: Copy + PartialEq>(uses: &[(T, Need)]) -> Result<Vec<(T, Need)>, Conflict> {
    let mut out: Vec<(T, Need)> = Vec::with_capacity(uses.len());
    for &(of, need) in uses {
        match out.iter().find(|(other, _)| *other == of) {
            Some(&(_, first)) if first != need => return Err(Conflict { first, second: need }),
            Some(_) => {}
            None => out.push((of, need)),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_texture_moves_only_when_its_use_changes() {
        assert_eq!(change(Need::Read, Need::Read), None);
        assert_eq!(change(Need::Target, Need::Target), None, "draws into one target: no barrier between them");
        assert_eq!(
            change(Need::Target, Need::Read),
            Some(Change::Transition { from: Need::Target, to: Need::Read })
        );
        assert_eq!(change(Need::Unordered, Need::Unordered), Some(Change::Unordered));
        assert_eq!(Need::Read.state(), 0xc0);
    }

    #[test]
    fn one_command_wants_each_texture_in_one_state() {
        let uses = [(1, Need::Target), (2, Need::Read), (3, Need::Read), (2, Need::Read)];
        assert_eq!(joined(&uses), Ok(vec![(1, Need::Target), (2, Need::Read), (3, Need::Read)]));
        let loops = [(1, Need::Target), (1, Need::Read)];
        assert_eq!(joined(&loops), Err(Conflict { first: Need::Target, second: Need::Read }));
    }

    /// The boot's frame: clear and draw into the plane, show it, draw into
    /// it again.
    #[test]
    fn the_planes_round_trip() {
        let mut now = Need::Read;
        let mut made = Vec::new();
        for wanted in [Need::Target, Need::Target, Need::Target, Need::CopySource, Need::Target] {
            made.extend(change(now, wanted));
            now = wanted;
        }
        assert_eq!(
            made,
            vec![
                Change::Transition { from: Need::Read, to: Need::Target },
                Change::Transition { from: Need::Target, to: Need::CopySource },
                Change::Transition { from: Need::CopySource, to: Need::Target },
            ]
        );
    }
}
