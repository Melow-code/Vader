//! `d3d12_xs.dll`: virtual memory setup, device creation, root signature
//! serialization. The device and everything it creates live in
//! `victory-gpu`.

use std::ffi::c_void;

use victory_gpu::device;
use victory_gpu::object::{HRESULT, Iid, Object};

use crate::{HleExport, HleModule};

/// Device creation; first hands the device the title's general allocator
/// (`XMemAlloc`, which honours the title's hooks) for resource memory.
extern "system" fn create_device(
    adapter: *const c_void,
    parameters: *const u32,
    iid: *const Iid,
    out: *mut *const Object,
) -> HRESULT {
    victory_gpu::resource::use_allocator(super::xmem::XMemAlloc, super::xmem::XMemFree);
    victory_gpu::resource::use_page_mapper(super::xmem::map_alias);
    victory_gpu::resource::use_many_page_mapper(super::xmem::map_aliases);
    #[cfg(windows)]
    victory_gpu::on_failure(host_gpu_failed);
    device::create(adapter, parameters, iid, out)
}

/// A host GPU failure ends the run like a crash: reported to the crash log,
/// then the process ends as the console ends a title.
#[cfg(windows)]
fn host_gpu_failed(what: &str) -> ! {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    victory_loader::log_crash(&format!("VIctory: host GPU failure: {what}"));
    const DXGI_ERROR_DEVICE_REMOVED: u32 = 0x887A_0005;
    // SAFETY: ends our own process.
    unsafe { TerminateProcess(GetCurrentProcess(), DXGI_ERROR_DEVICE_REMOVED) };
    unreachable!("the process has ended")
}

/// Translates `container` into the cache ([`use_shader_cache`]) ahead of
/// any run: whether it was there already, or why it does not translate.
pub fn precompile(container: &[u8]) -> Result<bool, String> {
    #[cfg(windows)]
    {
        victory_gpu::shader_cache::precompile(container)
    }
    #[cfg(not(windows))]
    {
        let _ = container;
        Err("no host".into())
    }
}

/// The fork's offline warm-up (`victory translate --warm`), by
/// [`precompile`]: whether it was translated now.
pub fn warm_shader(container: &[u8]) -> Result<bool, String> {
    #[cfg(windows)]
    {
        victory_gpu::shader_cache::precompile(container).map(|was_there| !was_there)
    }
    #[cfg(not(windows))]
    {
        let _ = container;
        Err("no shader cache on this host".into())
    }
}

/// Keeps the host's translations of the title's shaders in `dir` (a
/// folder of the cache) across runs, and its compiled pipelines beside it
/// (`pipelines`).
pub fn use_shader_cache(dir: std::path::PathBuf) {
    #[cfg(windows)]
    {
        victory_gpu::pipeline::use_pipeline_cache(dir.with_file_name("pipelines"));
        victory_gpu::shader_cache::use_shader_cache(dir);
    }
    #[cfg(not(windows))]
    let _ = dir;
}

/// Device creation by our own renderer (`VADER_RENDERER=1`): the same
/// allocator of the title for resource memory, then `vader-gpu`'s device.
/// Nothing of `victory-gpu` is called.
extern "system" fn create_device_ours(
    adapter: *const u8,
    parameters: *const u32,
    iid: *const vader_gpu::abi::iid::Iid,
    out: *mut vader_gpu::abi::This,
) -> vader_gpu::abi::Hresult {
    vader_gpu::resource::use_allocator(super::xmem::XMemAlloc, super::xmem::XMemFree);
    let (gpu_optimal, standard) = victory_gpu::console::current().title_memory();
    vader_gpu::dxgi::use_title_memory(gpu_optimal as u64, standard as u64);
    vader_gpu::census::use_title_image(crate::runtime::main_image().unwrap_or(0) as u64);
    vader_gpu::memory::title::use_make_real(super::xmem::make_real);
    vader_gpu::resource::upload::use_pipes(victory_gpu::console::current().pipes());
    vader_gpu::device::create(adapter, parameters, iid, out)
}

/// The module's exports with our own renderer: the same names, in the
/// same order, bound to `vader-gpu`.
fn exports_ours() -> Vec<HleExport> {
    use vader_gpu::{device, root};
    let export = |name, address| HleExport { name, address };
    vec![
        export("D3D12ConfigureVirtualMemoryX", device::configure_virtual_memory as *const () as usize),
        export("D3D12XboxCreateDevice", create_device_ours as *const () as usize),
        export("D3D12SerializeRootSignature", root::serialize as *const () as usize),
        export("D3D12SerializeVersionedRootSignature", root::serialize_versioned as *const () as usize),
        export("D3D12CreateRootSignatureDeserializer", root::create_deserializer as *const () as usize),
        export("IID_ID3D12Device", (&raw const device::IID) as usize),
    ]
}

pub(crate) fn module() -> HleModule {
    // The one switch between the two renderers. Unset (the default), the
    // list below is used exactly as before.
    if vader_gpu::enabled() {
        return HleModule { name: "d3d12x", dlls: &["d3d12_xs.dll"], exports: exports_ours() };
    }
    module_victory()
}

/// The exports of the old runtime, unchanged.
fn module_victory() -> HleModule {
    HleModule {
        name: "d3d12x",
        dlls: &["d3d12_xs.dll"],
        exports: vec![
            HleExport {
                name: "D3D12ConfigureVirtualMemoryX",
                address: device::configure_virtual_memory as *const () as usize,
            },
            HleExport {
                name: "D3D12XboxCreateDevice",
                address: create_device as *const () as usize,
            },
            HleExport {
                name: "D3D12SerializeRootSignature",
                address: victory_gpu::root::serialize as *const () as usize,
            },
            HleExport {
                name: "D3D12SerializeVersionedRootSignature",
                address: victory_gpu::root::serialize_versioned as *const () as usize,
            },
            // The AMD upscaler's (Series S).
            HleExport {
                name: "D3D12CreateRootSignatureDeserializer",
                address: victory_gpu::root::create_deserializer as *const () as usize,
            },
            // A data import: the title reads the id at this address.
            HleExport {
                name: "IID_ID3D12Device",
                address: (&raw const device::IID) as usize,
            },
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HleResolver, HostPolicy};
    use victory_loader::ImportResolver;
    use victory_loader::Resolution;
    use victory_pe::ImportSymbol;

    #[test]
    fn the_interface_id_import_is_bound_to_data() {
        let symbol = ImportSymbol::Name {
            hint: 0,
            name: "IID_ID3D12Device".into(),
        };
        let r = HleResolver::new(HostPolicy::none());
        let Resolution::Found { address, .. } = r.resolve("d3d12_xs.dll", &symbol) else {
            panic!("not bound");
        };
        // SAFETY: the address is our static id.
        assert_eq!(unsafe { *(address as *const [u8; 16]) }, device::IID);
    }
}

#[cfg(test)]
mod renderer_switch_tests {
    use super::*;

    fn bound(module: &HleModule) -> Vec<(&'static str, usize)> {
        module.exports.iter().map(|e| (e.name, e.address)).collect()
    }

    /// The default path: with `VADER_RENDERER` unset the module binds
    /// exactly what the old runtime's list binds, device creation included.
    #[test]
    fn without_the_variable_the_old_exports_are_bound_unchanged() {
        assert!(!vader_gpu::asks(None));
        if std::env::var_os("VADER_RENDERER").is_some() {
            return; // the run asked for ours: nothing to compare
        }
        let (now, old) = (module(), module_victory());
        assert_eq!(bound(&now), bound(&old));
        assert_eq!((now.name, now.dlls), (old.name, old.dlls));
        let created = now.exports.iter().find(|e| e.name == "D3D12XboxCreateDevice").unwrap();
        assert_eq!(created.address, create_device as *const () as usize);
    }

    /// Ours binds the same names in the same order, each to another
    /// address: no export of the old runtime is left in the list.
    #[test]
    fn our_exports_replace_every_one_of_the_old() {
        let (ours, old) = (exports_ours(), module_victory().exports);
        assert_eq!(ours.len(), old.len());
        for (ours, old) in ours.iter().zip(&old) {
            assert_eq!(ours.name, old.name);
            assert_ne!(ours.address, old.address, "{}", ours.name);
        }
        // The id the title imports as data is the device's.
        let id = ours.iter().find(|e| e.name == "IID_ID3D12Device").unwrap();
        // SAFETY: the address is our static id.
        assert_eq!(unsafe { *(id.address as *const [u8; 16]) }, victory_gpu::device::IID);
    }
}
