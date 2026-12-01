//! Pipeline states: the title's shaders and fixed state, and what the
//! host makes of them.
//!
//! Forced by the title: it hands us console shader containers (GFX10 code
//! for the console's GPU) and, for graphics, a stream of state. It makes
//! hundreds of pipelines while the first screens show and binds a handful
//! (245 were "being made" at once in the old runtime's log). So creation
//! only copies what the title passed; translation (`victory-shader`) and
//! the host pipeline happen when a draw first uses the pipeline, and a
//! pipeline never drawn costs its bytes and nothing else. A pipeline that
//! does not translate refuses its draws by name; it is never replaced by
//! another program.

use std::sync::{Arc, OnceLock};

use victory_shader::emit::HostShader;

use crate::abi::iid::{self, Iid};
use crate::abi::layout::{Bytecode, StreamDesc};
use crate::abi::object::{self, E_INVALIDARG, Header, Hresult, Kind, Slot, Table, This};
use crate::abi::read;
use crate::census;

pub mod layout;
pub mod state;
pub mod stream;
pub mod tables;

pub use stream::{GraphicsState, Stage};

/// One stage's console container, as the title passed it.
#[derive(Debug, Clone)]
pub struct Shader {
    pub stage: Stage,
    pub container: Arc<[u8]>,
}

impl Shader {
    /// The container's name in logs: the same sixteen digits the old
    /// runtime logs (`victory-gpu/src/pipeline.rs`), so that a line of ours
    /// can be matched to a line of its.
    pub fn name(&self) -> String {
        blake3::hash(&self.container).to_hex()[..16].to_owned()
    }
}

/// One element of the input layout, PC's structure with the semantic
/// name copied out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputElement {
    pub semantic: String,
    pub index: u32,
    pub format: u32,
    pub slot: u32,
    pub offset: u32,
    pub per_instance: bool,
    pub step_rate: u32,
}

/// The shaders translated, and what the host binds for them.
#[derive(Debug)]
pub struct Translated {
    pub stages: Vec<HostShader>,
    /// The tables each stage reads, in the order of `stages`.
    pub tables: Vec<Vec<tables::Table>>,
    pub layout: layout::RootLayout,
}

#[repr(C)]
pub struct Pipeline {
    header: Header,
    /// The title's state flush copies 32 bytes from here into its list
    /// (`victory-gpu/src/pipeline.rs`, `packet` at 0x10): zero, as every
    /// inline path is off.
    packet: [u32; 8],
    shaders: Vec<Shader>,
    state: Option<GraphicsState>,
    input: Vec<InputElement>,
    translated: OnceLock<Result<Translated, String>>,
    #[cfg(windows)]
    pub(crate) host: crate::host::PipelineSlot,
}
const _: () = assert!(std::mem::offset_of!(Pipeline, packet) == 0x10);

impl Kind for Pipeline {
    const KIND: census::Kind = census::Kind::Pipeline;
    fn has_table(table: *const Slot) -> bool {
        [FUNCTIONS.0.as_ptr()].contains(&table)
    }
    fn iids() -> &'static [Iid] {
        &[iid::PIPELINE, iid::PAGEABLE, iid::CHILD, iid::OBJECT]
    }
}

impl Pipeline {
    pub fn shaders(&self) -> &[Shader] {
        &self.shaders
    }
    pub fn state(&self) -> Option<&GraphicsState> {
        self.state.as_ref()
    }
    pub fn input(&self) -> &[InputElement] {
        &self.input
    }
    /// Its programs, as logs name them.
    pub fn name(&self) -> String {
        let names: Vec<String> = self.shaders.iter().map(|s| format!("{} {}", s.stage.name(), s.name())).collect();
        names.join(", ")
    }
    pub fn is_compute(&self) -> bool {
        self.shaders.iter().any(|s| s.stage == Stage::Compute)
    }

    /// The translation of every stage, made on first use and kept, with
    /// the reason kept too when a stage does not translate. It runs on a
    /// thread of ours: the translator recurses as deep as the program does,
    /// and the title's own threads have the stacks the title gave them.
    pub fn translated(&self) -> Result<&Translated, &str> {
        self.translated
            .get_or_init(|| {
                let shaders = &self.shaders;
                std::thread::scope(|scope| {
                    std::thread::Builder::new()
                        .name("vader-translate".to_owned())
                        .stack_size(64 << 20)
                        .spawn_scoped(scope, || translate(shaders))
                        .map_err(|e| format!("no thread to translate on: {e}"))?
                        .join()
                        .unwrap_or_else(|_| Err("the translator panicked".to_owned()))
                })
            })
            .as_ref()
            .map_err(String::as_str)
    }
}

/// Every stage of a pipeline, translated, with what each reads.
fn translate(shaders: &[Shader]) -> Result<Translated, String> {
    let mut stages = Vec::new();
    let mut read = Vec::new();
    for shader in shaders {
        let host = victory_shader::emit::translate(&shader.container)
            .map_err(|e| format!("the {} shader {} does not translate: {e}", shader.stage.name(), shader.name()))?;
        let from = tables::of_container(&shader.container, host.stage)
            .map_err(|e| format!("the {} shader {}: {e}", shader.stage.name(), shader.name()))?;
        read.push(from);
        stages.push(host);
    }
    let layout = layout::layout(&stages).map_err(|e| e.to_string())?;
    Ok(Translated { stages, tables: read, layout })
}

fn copy_shader(stage: Stage, code: Bytecode) -> Option<Shader> {
    let container = read::bytes(code.code as *const u8, usize::try_from(code.size).ok()?);
    (!container.is_empty()).then(|| Shader { stage, container: container.into() })
}

/// Hands the title the pipeline a parsed description makes.
fn from_parsed(parsed: stream::Parsed, wanted: *const Iid, out: *mut This) -> Hresult {
    let shaders: Vec<Shader> = parsed.shaders.iter().filter_map(|&(stage, code)| copy_shader(stage, code)).collect();
    let input = parsed.state.input_layout.map_or_else(Vec::new, |(at, count)| input_elements(at, count));
    let compute = shaders.iter().any(|s| s.stage == Stage::Compute);
    hand_out(shaders, (!compute).then_some(parsed.state), input, wanted, out)
}

/// Device method `CreateGraphicsPipelineState`: the plain description.
/// The old runtime keeps its shaders and none of its state, and draws
/// nothing with it, so the first screens do not need it; it is the same
/// structures as the stream's.
pub extern "system" fn create_graphics(
    _: This,
    desc: *const [u8; stream::PLAIN_BYTES],
    wanted: *const Iid,
    out: *mut This,
) -> Hresult {
    census::called(census::Kind::Device, 10);
    match read::value(desc) {
        Some(desc) => from_parsed(stream::parse_plain(&desc), wanted, out),
        None => E_INVALIDARG,
    }
}

fn hand_out(
    shaders: Vec<Shader>,
    state: Option<GraphicsState>,
    input: Vec<InputElement>,
    wanted: *const Iid,
    out: *mut This,
) -> Hresult {
    let pipeline = Box::new(Pipeline {
        header: Header::new(&FUNCTIONS),
        packet: [0; 8],
        shaders,
        state,
        input,
        translated: OnceLock::new(),
        #[cfg(windows)]
        host: Default::default(),
    });
    object::hand_out(pipeline, wanted, out)
}

/// PC's `D3D12_INPUT_ELEMENT_DESC`, the name as an address.
type RawElement = [u64; 4];

fn input_elements(at: u64, count: u32) -> Vec<InputElement> {
    read::array(at as *const RawElement, count.min(32))
        .into_iter()
        .map(|[name, index_format, slot_offset, class_rate]| InputElement {
            semantic: read::c_name(name as *const u8),
            index: index_format as u32,
            format: (index_format >> 32) as u32,
            slot: slot_offset as u32,
            offset: (slot_offset >> 32) as u32,
            per_instance: class_rate as u32 == 1,
            step_rate: (class_rate >> 32) as u32,
        })
        .collect()
}

/// Device method `CreatePipelineState`: a pipeline from a stream.
pub extern "system" fn create_stream(_: This, desc: *const StreamDesc, wanted: *const Iid, out: *mut This) -> Hresult {
    census::called(census::Kind::Device, 86);
    let Some(desc) = read::value(desc) else {
        return E_INVALIDARG;
    };
    let Ok(size) = usize::try_from(desc.size) else {
        return E_INVALIDARG;
    };
    let bytes = read::bytes(desc.stream as *const u8, size);
    let parsed = match stream::parse(&bytes) {
        Ok(parsed) => parsed,
        Err(why) => {
            census::unsupported_use(census::Kind::Device, 86, format_args!("{why}"));
            return E_INVALIDARG;
        }
    };
    from_parsed(parsed, wanted, out)
}

/// Device methods `CreateComputePipelineState` and the console's form with
/// extensions `(desc, extension count, extensions, iid, out)`: the shader
/// is kept. Its dispatches are refused at the list until compute is
/// written, so making the pipeline promises nothing we do not hold.
pub extern "system" fn create_compute_x(
    _: This,
    desc: *const [u64; 3],
    _extensions: u32,
    _extended: *const u8,
    wanted: *const Iid,
    out: *mut This,
) -> Hresult {
    census::called(census::Kind::Device, 62);
    // PC's description: the root signature, then the bytecode.
    let Some([_root, code, size]) = read::value(desc) else {
        return E_INVALIDARG;
    };
    let shaders = copy_shader(Stage::Compute, Bytecode { code, size }).into_iter().collect();
    hand_out(shaders, None, Vec::new(), wanted, out)
}

pub extern "system" fn create_compute(this: This, desc: *const [u64; 3], wanted: *const Iid, out: *mut This) -> Hresult {
    census::called(census::Kind::Device, 11);
    create_compute_x(this, desc, 0, std::ptr::null(), wanted, out)
}

extern "system" fn query(this: This, wanted: *const Iid, out: *mut This) -> Hresult {
    object::query::<Pipeline>(this, wanted, out)
}
extern "system" fn release(this: This) -> u32 {
    object::release::<Pipeline>(this)
}

static FUNCTIONS: Table<24> = {
    let mut f = object::table::<{ census::Kind::Pipeline as usize }, 24>();
    f[0] = query as Slot;
    f[2] = release as Slot;
    f[6] = object::set_name as Slot;
    f[7] = crate::device::parent as Slot;
    Table(f)
};

/// For tests of other modules: a pipeline with no shaders, as the title
/// would hold it.
#[cfg(test)]
pub(crate) fn test_pipeline() -> object::Ref<Pipeline> {
    let mut out = std::ptr::null();
    assert_eq!(hand_out(Vec::new(), Some(GraphicsState::default()), Vec::new(), &iid::PIPELINE, &mut out), object::S_OK);
    let held = object::Ref::of(out).expect("just made");
    object::release::<Pipeline>(out);
    held
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::object::S_OK;

    #[test]
    fn a_stream_makes_a_pipeline_with_its_shaders_copied() {
        let code = [0x44u8, 0x58, 0x42, 0x43, 1, 2, 3, 4];
        let mut stream = Vec::new();
        for (kind, len) in [(1u32, code.len() as u64), (2, 4)] {
            stream.extend(kind.to_le_bytes());
            stream.extend([0; 4]);
            stream.extend((code.as_ptr() as u64).to_le_bytes());
            stream.extend(len.to_le_bytes());
        }
        stream.extend(14u32.to_le_bytes());
        stream.extend(3u32.to_le_bytes());
        let desc = StreamDesc { size: stream.len() as u64, stream: stream.as_ptr() as u64 };
        let mut out = std::ptr::null();
        assert_eq!(create_stream(std::ptr::null(), &desc, &iid::PIPELINE, &mut out), S_OK);
        let pipeline = object::cast::<Pipeline>(out).unwrap();
        assert_eq!(pipeline.shaders().len(), 2);
        assert_eq!(&*pipeline.shaders()[0].container, &code);
        assert_eq!(&*pipeline.shaders()[1].container, &code[..4]);
        assert_eq!(pipeline.state().unwrap().topology_type, 3);
        // The title reads 32 zero bytes at +0x10.
        assert_eq!(crate::memory::title::read_vec(crate::memory::Span::new(out as u64 + 0x10, 32)).unwrap(), [0; 32]);
        // Bytes that are no container do not translate, and say why.
        assert!(pipeline.translated().unwrap_err().starts_with("the vertex shader ") && pipeline.translated().unwrap_err().contains(" does not translate: "));
        assert_eq!(object::release::<Pipeline>(out), 0);
    }

    #[test]
    fn a_compute_pipeline_keeps_its_shader_and_has_no_graphics_state() {
        let code = [9u8; 16];
        let desc = [0u64, code.as_ptr() as u64, 16];
        let mut out = std::ptr::null();
        assert_eq!(create_compute(std::ptr::null(), &desc, &iid::PIPELINE, &mut out), S_OK);
        let pipeline = object::cast::<Pipeline>(out).unwrap();
        assert!(pipeline.is_compute() && pipeline.state().is_none());
        object::release::<Pipeline>(out);
    }

    #[test]
    fn a_stream_with_an_unknown_subobject_is_refused() {
        let stream = [99u32, 0];
        let desc = StreamDesc { size: 8, stream: stream.as_ptr() as u64 };
        let mut out = std::ptr::null();
        assert_eq!(create_stream(std::ptr::null(), &desc, &iid::PIPELINE, &mut out), E_INVALIDARG);
    }
}
