//! The live resources, by serial and by where they start.
//!
//! Forced by the title: a view names a resource it may have released, and
//! a view of placed memory names an address at which a resource may stand.
//! Views keep a serial, never a pointer, so that a view of a released
//! resource finds nothing instead of freed memory.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use super::Resource;
use crate::abi::object::{Ref, This};

#[derive(Default)]
struct Live {
    by_serial: BTreeMap<u64, usize>,
    by_start: BTreeSet<(u64, u64)>,
}

static LIVE: Mutex<Live> = Mutex::new(Live { by_serial: BTreeMap::new(), by_start: BTreeSet::new() });

fn live() -> std::sync::MutexGuard<'static, Live> {
    LIVE.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn add(serial: u64, start: u64, at: usize) {
    let mut live = live();
    live.by_serial.insert(serial, at);
    live.by_start.insert((start, serial));
}

pub(super) fn remove(serial: u64, start: u64) {
    let mut live = live();
    live.by_serial.remove(&serial);
    live.by_start.remove(&(start, serial));
}

/// A reference to the live resource with this serial.
pub fn find(serial: u64) -> Option<Ref<Resource>> {
    let live = live();
    let at = *live.by_serial.get(&serial)?;
    // Under the lock: a resource being dropped waits for it to leave the
    // map, so the pointer is still a resource; `of_alive` refuses one
    // whose count already reached zero.
    Ref::of_alive(at as This)
}

/// The live resources that start at `address`, the newest first.
pub fn starting_at(address: u64) -> Vec<Ref<Resource>> {
    let live = live();
    live.by_start
        .range((address, 0)..=(address, u64::MAX))
        .rev()
        .filter_map(|(_, serial)| Ref::of_alive(*live.by_serial.get(serial)? as This))
        .collect()
}
