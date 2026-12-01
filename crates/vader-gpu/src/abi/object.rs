//! Wha    if !T::has_table(table) { every console graphics object starts with, and the tables the
//! title calls it through. One of the crate's `unsafe` modules.
//!
//! The layout (a table pointer, bookkeeping bits, a reference count; tables
//! that begin with `IUnknown`'s three slots) is the console's, as
//! `victory-gpu/src/object.rs` established it. The table of failing slots
//! made by a macro over slot numbers is that file's technique.
//!
//! # Why this is sound
//!
//! * A [`Header`] is the first field of every object we hand out, each a
//!   `repr(C)` struct in a `Box` (or a `static`). The pointer the title
//!   holds is that allocation's address.
//! * [`cast`] turns a pointer back into its type only when the header's
//!   table is one of that type's own tables. A pointer to another kind of
//!   object, or null, gives `None`. It trusts that a non-null pointer the
//!   title passes as an object points at readable memory, which the
//!   interface's contract says.
//! * The title owns references by count, as in COM. [`release`] frees the
//!   box when the count reaches zero, and nothing in the crate keeps a
//!   borrowed `&T` past the call that made it: what must outlive the call
//!   is held in an `Arc` inside the object and cloned out.
//! * Tables are `static`, immutable, and hold function addresses only.
// The functions here take raw pointers from the title and are safe to
// call with any of them for the reasons above; marking each `unsafe` would
// only move the same argument to every entry point.
#![allow(unsafe_code, clippy::not_unsafe_ptr_arg_deref)]

use std::sync::atomic::{AtomicU32, Ordering};

use super::iid::{self, Iid};
use crate::census;

pub type Hresult = i32;
pub const S_OK: Hresult = 0;
pub const S_FALSE: Hresult = 1;
pub const E_NOTIMPL: Hresult = 0x8000_4001_u32 as i32;
pub const E_NOINTERFACE: Hresult = 0x8000_4002_u32 as i32;
pub const E_POINTER: Hresult = 0x8000_4003_u32 as i32;
pub const E_FAIL: Hresult = 0x8000_4005_u32 as i32;
pub const E_INVALIDARG: Hresult = 0x8007_0057_u32 as i32;
pub const E_OUTOFMEMORY: Hresult = 0x8007_000E_u32 as i32;
/// What DXGI returns for an adapter or output index past the last.
pub const NOT_FOUND: Hresult = 0x887A_0002_u32 as i32;
pub const MORE_DATA: Hresult = 0x887A_0003_u32 as i32;

pub type Slot = *const ();

#[repr(C)]
pub struct Header {
    table: *const Slot,
    /// Device index and bookkeeping bits the title's inlined code reads:
    /// all zero.
    bits: u32,
    refs: AtomicU32,
}
const _: () = assert!(size_of::<Header>() == 0x10);
// SAFETY: the table is static and immutable; the count is atomic.
unsafe impl Sync for Header {}
// SAFETY: as above; nothing in a header is tied to a thread.
unsafe impl Send for Header {}

pub type This = *const Header;

impl Header {
    pub const fn new<const N: usize>(table: &'static Table<N>) -> Header {
        Header { table: table.0.as_ptr(), bits: 0, refs: AtomicU32::new(0) }
    }

    pub fn references(&self) -> u32 {
        self.refs.load(Ordering::Acquire)
    }
}

#[repr(transparent)]
pub struct Table<const N: usize>(pub [Slot; N]);
// SAFETY: function addresses only.
unsafe impl<const N: usize> Sync for Table<N> {}

/// A kind of object the title holds: its place in the census, the tables
/// its headers may point at, and the interface ids it answers to.
pub trait Kind: Sized + Send + Sync + 'static {
    const KIND: census::Kind;
    /// Whether `table` is one of this kind's own call tables.
    fn has_table(table: *const Slot) -> bool;
    fn iids() -> &'static [Iid];
}

/// The object behind a pointer the title passed, if it is a `T`.
pub fn cast<'a, T: Kind>(this: This) -> Option<&'a T> {
    if this.is_null() {
        return None;
    }
    // SAFETY: non-null and, by the interface's contract, an object: its
    // first word is a table pointer (module notes).
    let table = unsafe { (*this).table };
    if !T::has_table(table) {
        return None;
    }
    // SAFETY: the table is one of `T`'s, and only headers that start a
    // live `T` point at those; the title holds a reference for the call.
    Some(unsafe { &*this.cast::<T>() })
}

/// One more reference. For an object of any kind.
pub extern "system" fn add_ref(this: This) -> u32 {
    if this.is_null() {
        return 0;
    }
    // SAFETY: an object of ours, by the interface's contract.
    unsafe { &*this }.refs.fetch_add(1, Ordering::AcqRel) + 1
}

/// One reference fewer on an object that is never freed (the device).
pub extern "system" fn release_static(this: This) -> u32 {
    if this.is_null() {
        return 0;
    }
    // SAFETY: an object of ours, by the interface's contract.
    let refs = &unsafe { &*this }.refs;
    let _ = refs.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1));
    refs.load(Ordering::Acquire)
}

/// One reference fewer on a boxed `T`; the last one frees it.
pub fn release<T: Kind>(this: This) -> u32 {
    let Some(object) = cast::<T>(this) else {
        return 0;
    };
    // SAFETY: `cast` found a live `T`, whose header is its first field.
    let refs = &unsafe { &*this }.refs;
    match refs.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1)) {
        Ok(1) => {
            let _ = object;
            // SAFETY: the count went from one to zero, once: this call owns
            // the box that `hand_out` leaked.
            drop(unsafe { Box::from_raw(this.cast_mut().cast::<T>()) });
            0
        }
        Ok(n) => n - 1,
        Err(_) => 0,
    }
}


/// A reference of our own to an object the title holds: what a recorded
/// command, a kept signal or a submission in flight names. The object
/// lives until the last of these and the title's own references are gone,
/// whichever comes last (the title may release a resource whose commands
/// it has recorded but not yet submitted).
pub struct Ref<T: Kind>(std::ptr::NonNull<T>);

// SAFETY: a `Ref` is a counted reference to a `T`, like an `Arc<T>`, and
// `Kind` requires `T: Send + Sync`.
unsafe impl<T: Kind> Send for Ref<T> {}
// SAFETY: as above.
unsafe impl<T: Kind> Sync for Ref<T> {}

impl<T: Kind> Ref<T> {
    /// An object of ours that the title holds no pointer to, with one
    /// reference: this one.
    pub fn new(object: Box<T>) -> Ref<T> {
        let at = Box::into_raw(object);
        add_ref(at.cast_const().cast());
        // SAFETY: a box's pointer is not null, and the count just became
        // one, which is this reference.
        Ref(unsafe { std::ptr::NonNull::new_unchecked(at) })
    }

    /// One more reference to the `T` at `this`; `None` if it is not one.
    pub fn of(this: This) -> Option<Ref<T>> {
        let object = cast::<T>(this)?;
        add_ref(this);
        Some(Ref(std::ptr::NonNull::from(object)))
    }

    /// As [`Ref::of`], for a pointer found in a registry of live objects
    /// while its lock is held: refuses an object whose count already
    /// reached zero (it is being freed, and waits for that lock).
    pub fn of_alive(this: This) -> Option<Ref<T>> {
        let object = cast::<T>(this)?;
        // SAFETY: `cast` found a `T`; the registry's lock keeps its memory
        // from being freed while we look (module notes).
        let refs = &unsafe { &*this }.refs;
        refs.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| (n > 0).then_some(n + 1)).ok()?;
        Some(Ref(std::ptr::NonNull::from(object)))
    }

    /// The pointer the title knows the object by.
    pub fn this(&self) -> This {
        self.0.as_ptr().cast_const().cast()
    }

    /// Whether two references name one object.
    pub fn same(&self, other: &Ref<T>) -> bool {
        self.0 == other.0
    }
}

impl<T: Kind> std::ops::Deref for Ref<T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: this reference keeps the count above zero, so the box
        // `hand_out` leaked is alive.
        unsafe { self.0.as_ref() }
    }
}

impl<T: Kind> Clone for Ref<T> {
    fn clone(&self) -> Self {
        add_ref(self.this());
        Ref(self.0)
    }
}

impl<T: Kind> Drop for Ref<T> {
    fn drop(&mut self) {
        release::<T>(self.this());
    }
}

impl<T: Kind> std::fmt::Debug for Ref<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {:p}", T::KIND.name(), self.0)
    }
}

/// Writes an object pointer to the title's out-parameter with one more
/// reference, or null. `E_POINTER` if the title gave no place for it.
fn answer(found: Option<This>, out: *mut This) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    let (value, hr) = match found {
        Some(object) => {
            add_ref(object);
            (object, S_OK)
        }
        None => (std::ptr::null(), E_NOINTERFACE),
    };
    // SAFETY: non-null; the title passes room for a pointer.
    unsafe { out.write(value) };
    hr
}

/// An interface query on `this`, a `T`: itself if `T` answers to the id.
pub fn query<T: Kind>(this: This, wanted: *const Iid, out: *mut This) -> Hresult {
    let known = super::read::value(wanted).is_some_and(|w| iid::answers(&w, T::iids()));
    if !known {
        let asked = super::read::value(wanted).map(|w| iid::text(&w)).unwrap_or_default();
        tracing::warn!(object = T::KIND.name(), iid = %asked, "an interface this object does not have");
    }
    answer(known.then_some(this), out)
}

/// A pointer to a static object (the device, the adapter), as `found`.
pub fn hand_static(found: Option<This>, out: *mut This) -> Hresult {
    answer(found, out)
}

/// Hands a new object to the title if `T` answers to the id it asks for.
/// A null out-parameter asks only whether creation would succeed.
pub fn hand_out<T: Kind>(object: Box<T>, wanted: *const Iid, out: *mut This) -> Hresult {
    if !super::read::value(wanted).is_some_and(|w| iid::answers(&w, T::iids())) {
        return answer(None, out);
    }
    if out.is_null() {
        return S_FALSE;
    }
    answer(Some(Box::into_raw(object).cast_const().cast()), out)
}

/// A slot nothing is written for: reported once by the census, with the
/// call's name and the shape of its first arguments, then `E_NOTIMPL`.
/// The three words after `this` are the argument registers, which hold
/// something whatever the call's real arguments are.
extern "system" fn missing<const KIND: usize, const SLOT: usize>(
    _this: This,
    a: usize,
    b: usize,
    c: usize,
) -> Hresult {
    census::unsupported(census::Kind::from_index(KIND), SLOT, [a, b, c], "not written yet");
    E_NOTIMPL
}

macro_rules! missing {
    ($kind:ident; $($slot:literal)*) => { [$(missing::<$kind, $slot> as Slot),*] };
}

/// A table of `N` failing slots with `AddRef` in place; each kind fills in
/// what it has. Tables are longer than the interfaces we know, so that a
/// method a newer title adds is reported instead of running past the end.
pub const fn table<const KIND: usize, const N: usize>() -> [Slot; N] {
    let all = missing!(KIND;
        0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31
        32 33 34 35 36 37 38 39 40 41 42 43 44 45 46 47 48 49 50 51 52 53 54 55 56 57 58 59 60
        61 62 63 64 65 66 67 68 69 70 71 72 73 74 75 76 77 78 79 80 81 82 83 84 85 86 87 88 89
        90 91 92 93 94 95 96 97 98 99 100 101 102 103 104 105 106 107 108 109 110 111 112 113
        114 115 116 117 118 119 120 121 122 123 124 125 126 127 128 129 130 131 132 133 134 135
        136 137 138 139 140 141 142 143 144 145 146 147 148 149 150 151 152 153 154 155 156 157
        158 159
    );
    assert!(N <= all.len());
    let mut table = [std::ptr::null(); N];
    let mut i = 0;
    while i < N {
        table[i] = all[i];
        i += 1;
    }
    table[1] = add_ref as Slot;
    table
}

/// The object method `SetName`: names only label objects for a debugger.
/// Kept in the log at debug level, so a census line can be matched to one.
pub extern "system" fn set_name(this: This, name: *const u16) -> Hresult {
    tracing::debug!(object = ?this, name = %super::read::name(name), "named by the title");
    S_OK
}

/// Calls slot `offset / 8` of an object as an `F`. For tests, which play
/// the title.
#[cfg(test)]
pub fn slot<F: Copy>(object: This, offset: usize) -> F {
    // SAFETY (test): `object` is ours and its table has the slot.
    let f = unsafe { *(*object).table.add(offset / 8) };
    // SAFETY (test): the caller names the slot's signature.
    unsafe { std::mem::transmute_copy(&f) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(C)]
    struct Probe {
        header: Header,
        dropped: std::sync::Arc<AtomicU32>,
    }
    impl Drop for Probe {
        fn drop(&mut self) {
            self.dropped.fetch_add(1, Ordering::SeqCst);
        }
    }
    extern "system" fn probe_release(this: This) -> u32 {
        release::<Probe>(this)
    }
    static PROBE_TABLE: Table<12> = {
        let mut t = table::<{ census::Kind::Fence as usize }, 12>();
        t[2] = probe_release as Slot;
        Table(t)
    };
    impl Kind for Probe {
        const KIND: census::Kind = census::Kind::Fence;
        fn has_table(table: *const Slot) -> bool {
            [PROBE_TABLE.0.as_ptr()].contains(&table)
        }
        fn iids() -> &'static [Iid] {
            &iid::FENCES
        }
    }

    #[repr(C)]
    struct Other {
        header: Header,
    }
    static OTHER_TABLE: Table<4> = Table(table::<{ census::Kind::Heap as usize }, 4>());
    impl Kind for Other {
        const KIND: census::Kind = census::Kind::Heap;
        fn has_table(table: *const Slot) -> bool {
            [OTHER_TABLE.0.as_ptr()].contains(&table)
        }
        fn iids() -> &'static [Iid] {
            &[iid::HEAP]
        }
    }

    fn probe(dropped: &std::sync::Arc<AtomicU32>) -> This {
        let mut out = std::ptr::null();
        let made = Box::new(Probe { header: Header::new(&PROBE_TABLE), dropped: dropped.clone() });
        assert_eq!(hand_out(made, &iid::FENCES[0], &mut out), S_OK);
        out
    }

    #[test]
    fn the_last_release_frees_the_object_once() {
        let dropped = std::sync::Arc::new(AtomicU32::new(0));
        let this = probe(&dropped);
        assert_eq!(add_ref(this), 2);
        assert_eq!(slot::<extern "system" fn(This) -> u32>(this, 0x10)(this), 1);
        assert_eq!(dropped.load(Ordering::SeqCst), 0);
        assert_eq!(release::<Probe>(this), 0);
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_pointer_of_another_kind_is_not_cast() {
        let dropped = std::sync::Arc::new(AtomicU32::new(0));
        let this = probe(&dropped);
        assert!(cast::<Probe>(this).is_some());
        assert!(cast::<Other>(this).is_none());
        assert!(cast::<Probe>(std::ptr::null()).is_none());
        // Released as the wrong kind: nothing happens, nothing is freed.
        assert_eq!(release::<Other>(this), 0);
        assert_eq!(dropped.load(Ordering::SeqCst), 0);
        assert_eq!(release::<Probe>(this), 0);
    }

    #[test]
    fn an_unknown_interface_and_a_dry_run_hand_out_nothing() {
        let dropped = std::sync::Arc::new(AtomicU32::new(0));
        let make = || Box::new(Probe { header: Header::new(&PROBE_TABLE), dropped: dropped.clone() });
        let mut out: This = std::ptr::dangling();
        assert_eq!(hand_out(make(), &iid::HEAP, &mut out), E_NOINTERFACE);
        assert!(out.is_null());
        assert_eq!(hand_out(make(), &iid::FENCES[1], std::ptr::null_mut()), S_FALSE);
        assert_eq!(dropped.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_slot_nothing_is_written_for_fails_and_is_counted() {
        let dropped = std::sync::Arc::new(AtomicU32::new(0));
        let this = probe(&dropped);
        let missing = slot::<extern "system" fn(This, usize, usize, usize) -> Hresult>(this, 0x58);
        assert_eq!(missing(this, 0, 5, 0x7ff0_0000_1000), E_NOTIMPL);
        assert_eq!(missing(this, 0, 5, 0x7ff0_0000_1000), E_NOTIMPL);
        assert!(census::unsupported_calls(census::Kind::Fence, 11) >= 2);
        release::<Probe>(this);
    }
}
