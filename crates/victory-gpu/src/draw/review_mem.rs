//! Review of work/neo-memory: the pass over textures picked by index, for the
//! test of the whole turn in `resource/review_mem.rs`.
use super::*;

/// The frame's pass over the view heap `heap`, recorded on `list`; as before
/// a bake if `bake` (its budget, whatever the card's room).
pub(crate) fn pass(list: &HostList, heap: This, bake: bool) {
    let heap = crate::descriptor::heap(heap);
    let host = heap.host().unwrap();
    if bake {
        PASS_BUDGET.set(Some((1000, 1 << 30, true)));
    }
    State::default().heap_textures(list, heap, host, None);
    PASS_BUDGET.set(None);
}
