//! Root signatures.
//!
//! Forced by the title: it serializes a root signature description with
//! the console's serializer, then creates the signature from the blob and
//! sets it on its lists. Its shaders, though, do not go through the
//! signature's tables: translated, they read user data and index the
//! heaps (`crate::pipeline::layout`), and the host's root signature is
//! made from that. So the title's signature is kept as the bytes it gave
//! (an object the title can hold and release) and setting it on a list
//! changes nothing we draw with.
//!
//! The serializer exports are the host's own `d3d12.dll` functions: the
//! description is laid out as on PC, and the blob that comes back works
//! as the console's (`victory-gpu/src/root.rs` established both, and that
//! the console's flags, bit 24 and up, must be dropped first). They touch
//! no device.

use crate::abi::iid::{self, Iid};
use crate::abi::object::{self, E_INVALIDARG, Header, Hresult, Kind, Slot, Table, This};
use crate::abi::read;
use crate::census;

#[repr(C)]
pub struct RootSignature {
    header: Header,
    blob: Vec<u8>,
}

impl Kind for RootSignature {
    const KIND: census::Kind = census::Kind::RootSignature;
    fn has_table(table: *const Slot) -> bool {
        [FUNCTIONS.0.as_ptr()].contains(&table)
    }
    fn iids() -> &'static [Iid] {
        &[iid::ROOT_SIGNATURE, iid::CHILD, iid::OBJECT]
    }
}

impl RootSignature {
    pub fn blob(&self) -> &[u8] {
        &self.blob
    }
}

/// Device method `CreateRootSignature(nodes, blob, size, iid, out)`.
pub extern "system" fn create(
    _: This,
    _nodes: u32,
    blob: *const u8,
    size: usize,
    wanted: *const Iid,
    out: *mut This,
) -> Hresult {
    census::called(census::Kind::Device, 16);
    let blob = read::bytes(blob, size);
    if blob.is_empty() {
        return E_INVALIDARG;
    }
    object::hand_out(Box::new(RootSignature { header: Header::new(&FUNCTIONS), blob }), wanted, out)
}

extern "system" fn query(this: This, wanted: *const Iid, out: *mut This) -> Hresult {
    object::query::<RootSignature>(this, wanted, out)
}
extern "system" fn release(this: This) -> u32 {
    object::release::<RootSignature>(this)
}

static FUNCTIONS: Table<24> = {
    let mut f = object::table::<{ census::Kind::RootSignature as usize }, 24>();
    f[0] = query as Slot;
    f[2] = release as Slot;
    f[6] = object::set_name as Slot;
    f[7] = crate::device::parent as Slot;
    Table(f)
};

/// The console's own flag bits of a root signature description.
pub const CONSOLE_FLAGS: u32 = 0xff00_0000;

/// `d3d12_xs!D3D12SerializeRootSignature(desc, version, blob, error)`.
pub extern "system" fn serialize(desc: *const [u64; 5], version: u32, blob: *mut u64, error: *mut u64) -> Hresult {
    #[cfg(windows)]
    {
        crate::host::raw::serialize_root(desc, version, blob, error)
    }
    #[cfg(not(windows))]
    {
        let _ = (desc, version, blob, error);
        object::E_NOTIMPL
    }
}

/// `d3d12_xs!D3D12SerializeVersionedRootSignature(desc, blob, error)`.
pub extern "system" fn serialize_versioned(desc: *const [u64; 6], blob: *mut u64, error: *mut u64) -> Hresult {
    #[cfg(windows)]
    {
        crate::host::raw::serialize_versioned_root(desc, blob, error)
    }
    #[cfg(not(windows))]
    {
        let _ = (desc, blob, error);
        object::E_NOTIMPL
    }
}

/// `d3d12_xs!D3D12CreateRootSignatureDeserializer(blob, size, iid, out)`.
pub extern "system" fn create_deserializer(blob: *const u8, size: usize, wanted: *const Iid, out: *mut u64) -> Hresult {
    if blob.is_null() || size == 0 || wanted.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    #[cfg(windows)]
    {
        crate::host::raw::deserialize_root(blob, size, wanted, out)
    }
    #[cfg(not(windows))]
    {
        object::E_NOTIMPL
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::object::S_OK;

    #[test]
    fn the_signature_keeps_the_titles_bytes_and_answers_as_a_child() {
        let blob = [1u8, 2, 3, 4, 5];
        let mut out = std::ptr::null();
        assert_eq!(create(std::ptr::null(), 0, blob.as_ptr(), blob.len(), &iid::ROOT_SIGNATURE, &mut out), S_OK);
        assert_eq!(object::cast::<RootSignature>(out).unwrap().blob(), &blob);
        let mut same = std::ptr::null();
        assert_eq!(query(out, &iid::CHILD, &mut same), S_OK);
        assert_eq!(same, out);
        assert_eq!(release(out), 1);
        assert_eq!(release(out), 0);
        assert_eq!(create(std::ptr::null(), 0, std::ptr::null(), 0, &iid::ROOT_SIGNATURE, &mut out), E_INVALIDARG);
    }
}
