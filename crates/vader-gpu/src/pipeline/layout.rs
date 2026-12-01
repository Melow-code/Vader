//! What the host binds for translated shaders: the root layout, and the
//! user data of a draw.
//!
//! Forced by the title: its shaders are console programs that read "user
//! data" registers the console fills from the root arguments, and index
//! the descriptor heaps directly. `victory-shader` translates them to
//! DXIL with a fixed contract (its `emit` module notes): user data is a
//! constant buffer at `b0, space 0` of each stage; root views keep the
//! title's root parameter index as `b<i>`/`t<i>`/`u<i>` in space 1;
//! immediate samplers are static samplers `s<n>, space 0` of the stage;
//! every other descriptor comes from the heaps by index. This module
//! turns that contract into a list of root parameters, and fills the user
//! data of one draw from the title's root arguments. Both are plain data,
//! tested here; the host only executes them.
//!
//! User data is bound as root constants: a draw of the first screens has
//! four to eight dwords of it, and constants need no memory of their own
//! that a fence would have to guard.

use victory_shader::emit::{
    HostShader, SLOT_MEMORY, SLOT_STRIDES, SLOT_TABLE_STRIDES, StaticSampler, USER_DISPATCH_THREADS_X, USER_PIXEL_MASK,
    USER_ROOT_ADDRESS, USER_VIEW_BIAS,
};
use victory_shader::{HwStage, RootType};

use crate::command::RootView;
use crate::graph::{RootArg, RootArgs};

/// One root parameter of the host's root signature, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Param {
    /// The stage's user data: this many root constants at `b0, space 0`,
    /// visible to that stage only.
    UserData(HwStage, u32),
    /// A root view at register `index` of space 1, visible to all stages.
    View(RootView, u8),
}

impl Param {
    /// Dwords it takes of the host's root signature.
    pub const fn cost(self) -> u32 {
        match self {
            Param::UserData(_, dwords) => dwords,
            Param::View(..) => 2,
        }
    }
}

/// Dwords a host root signature holds.
const MOST: u32 = 64;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RootLayout {
    pub params: Vec<Param>,
    /// Static samplers: the stage that sees it, its register, what it is.
    pub samplers: Vec<(HwStage, u32, StaticSampler)>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LayoutError {
    #[error("the {0:?} stage selects heap views from root state at bind time, which is not written")]
    RootIndexedViews(HwStage),
    #[error("the {stage:?} stage reads {what}, which the host does not keep")]
    HostTable { stage: HwStage, what: &'static str },
    #[error("the root signature would take {0} dwords of {MOST}")]
    TooLarge(u32),
    #[error("root parameter {slot} feeds user data as {root:?}, which is not written")]
    RootKind { slot: u8, root: RootType },
    #[error("root parameter {slot} is a descriptor table but the title set {found}")]
    NotATable { slot: u8, found: &'static str },
    #[error("root parameter {0} is a table the program reads, but the container lists no descriptor of it")]
    Unlisted(u8),
}

/// Root views that are the translator's own, not the title's: what each is.
fn host_table(kind: RootView, index: u8) -> Option<&'static str> {
    match (kind, index) {
        (RootView::Shader, SLOT_STRIDES) => Some("the strides of every view of the heap"),
        (RootView::Shader, SLOT_TABLE_STRIDES) => Some("the kinds of its tables' views"),
        (RootView::Shader, SLOT_MEMORY) => Some("title memory by address"),
        (RootView::Unordered, 252..) => Some("a fault or meeting buffer"),
        _ => None,
    }
}

/// The root layout the translated `stages` of one pipeline need.
pub fn layout(stages: &[HostShader]) -> Result<RootLayout, LayoutError> {
    let mut out = RootLayout::default();
    let mut views: Vec<(RootView, u8)> = Vec::new();
    for shader in stages {
        if !shader.root_indexed_views.is_empty() {
            return Err(LayoutError::RootIndexedViews(shader.stage));
        }
        let dwords = shader.user_data_dwords();
        if dwords > 0 {
            out.params.push(Param::UserData(shader.stage, dwords));
        }
        let kinds = [
            (RootView::Constants, &shader.root_cbvs),
            (RootView::Shader, &shader.root_srvs),
            (RootView::Unordered, &shader.root_uavs),
        ];
        for (kind, indices) in kinds {
            for &index in indices {
                if let Some(what) = host_table(kind, index) {
                    return Err(LayoutError::HostTable { stage: shader.stage, what });
                }
                if !views.contains(&(kind, index)) {
                    views.push((kind, index));
                }
            }
        }
        for (register, sampler) in shader.static_samplers.iter().enumerate() {
            out.samplers.push((shader.stage, register as u32, *sampler));
        }
    }
    out.params.extend(views.into_iter().map(|(kind, index)| Param::View(kind, index)));
    let cost = out.params.iter().map(|p| p.cost()).sum();
    if cost > MOST {
        return Err(LayoutError::TooLarge(cost));
    }
    Ok(out)
}

/// Where the host put a draw's tables: root parameter, then the byte
/// offset of the copy's first slot in the host's heap (the unit the
/// console's code adds offsets in: 32 a view, 16 a sampler).
pub type Placed = [(u8, u32)];

/// The user data of `shader` for one draw: each dword from the root
/// argument the shader says it comes from, tables from where the host
/// copied them. A constant the title never set reads as zero.
pub fn user_data(shader: &HostShader, root: &RootArgs, tables: &Placed) -> Result<Vec<u32>, LayoutError> {
    let mut data = vec![0u32; shader.user_data_dwords() as usize];
    for entry in &shader.user_data {
        let argument = root.0.get(&u32::from(entry.slot));
        let value = match (entry.root, argument) {
            (RootType::Constants, Some(RootArg::Constants(words))) => {
                words.get(entry.dword as usize).copied().unwrap_or(0)
            }
            (RootType::Constants, _) => 0,
            (RootType::Table, Some(RootArg::Table(_))) => tables
                .iter()
                .find(|(slot, _)| *slot == entry.slot)
                .map(|&(_, offset)| offset)
                .ok_or(LayoutError::Unlisted(entry.slot))?,
            (RootType::Table, other) => {
                let found = match other {
                    None => "nothing",
                    Some(RootArg::Constants(_)) => "constants",
                    Some(RootArg::View(..)) => "a root view",
                    Some(RootArg::Table(_)) => unreachable!("matched above"),
                };
                return Err(LayoutError::NotATable { slot: entry.slot, found });
            }
            // Our copies of what a root view names start where the view
            // starts, so nothing lies before it.
            (RootType::Other(USER_VIEW_BIAS), _) => 0,
            (RootType::Other(USER_ROOT_ADDRESS), Some(&RootArg::View(_, address))) => address as u32,
            (RootType::Other(k), Some(&RootArg::View(_, address))) if k == USER_ROOT_ADDRESS + 1 => (address >> 32) as u32,
            // Every pixel of a quad, and every thread of a group.
            (RootType::Other(USER_PIXEL_MASK), _) => 0xf,
            (RootType::Other(USER_DISPATCH_THREADS_X), _) => 0,
            (root, _) => return Err(LayoutError::RootKind { slot: entry.slot, root }),
        };
        data[entry.index as usize] = value;
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use victory_shader::emit::UserData;

    fn shader(stage: HwStage) -> HostShader {
        HostShader {
            stage,
            dxil: Vec::new(),
            user_data: Vec::new(),
            samplers: Vec::new(),
            static_samplers: Vec::new(),
            root_cbvs: Vec::new(),
            root_srvs: Vec::new(),
            root_uavs: Vec::new(),
            root_indexed_views: Vec::new(),
        }
    }

    fn sampler(filter: u32) -> StaticSampler {
        StaticSampler {
            filter,
            address: [1, 1, 1],
            mip_lod_bias: 0.0,
            max_anisotropy: 1,
            comparison: 0,
            border: 0,
            min_lod: 0.0,
            max_lod: 16.0,
        }
    }

    #[test]
    fn each_stage_gets_its_user_data_and_root_views_are_shared() {
        let mut vs = shader(HwStage::Vs);
        vs.user_data = vec![UserData { index: 2, slot: 1, root: RootType::Constants, dword: 0 }];
        vs.root_cbvs = vec![3];
        vs.root_srvs = vec![5];
        let mut ps = shader(HwStage::Ps);
        ps.user_data = vec![UserData { index: 4, slot: 0, root: RootType::Table, dword: 0 }];
        ps.root_cbvs = vec![3];
        ps.static_samplers = vec![sampler(0x15), sampler(0)];
        let layout = layout(&[vs, ps]).unwrap();
        assert_eq!(
            layout.params,
            vec![
                Param::UserData(HwStage::Vs, 4),
                Param::UserData(HwStage::Ps, 8),
                Param::View(RootView::Constants, 3),
                Param::View(RootView::Shader, 5),
            ]
        );
        let registers: Vec<(HwStage, u32)> = layout.samplers.iter().map(|s| (s.0, s.1)).collect();
        assert_eq!(registers, vec![(HwStage::Ps, 0), (HwStage::Ps, 1)]);
    }

    #[test]
    fn a_shader_that_reads_no_user_data_gets_no_parameter_for_it() {
        assert_eq!(layout(&[shader(HwStage::Vs)]).unwrap().params, vec![]);
    }

    #[test]
    fn a_signature_past_the_hosts_size_and_the_translators_own_tables_are_refused() {
        let mut big = shader(HwStage::Ps);
        big.user_data = vec![UserData { index: 60, slot: 0, root: RootType::Constants, dword: 0 }];
        assert_eq!(layout(&[big.clone()]).unwrap().params, vec![Param::UserData(HwStage::Ps, 64)]);
        big.root_cbvs = vec![1];
        assert_eq!(layout(&[big]), Err(LayoutError::TooLarge(66)));
        let mut strides = shader(HwStage::Vs);
        strides.root_srvs = vec![SLOT_STRIDES];
        assert!(matches!(layout(&[strides]), Err(LayoutError::HostTable { stage: HwStage::Vs, .. })));
    }

    #[test]
    fn user_data_takes_constants_and_table_offsets() {
        let mut ps = shader(HwStage::Ps);
        ps.user_data = vec![
            UserData { index: 0, slot: 2, root: RootType::Table, dword: 0 },
            UserData { index: 1, slot: 4, root: RootType::Constants, dword: 1 },
            UserData { index: 3, slot: 9, root: RootType::Other(USER_VIEW_BIAS), dword: 0 },
            UserData { index: 4, slot: 9, root: RootType::Other(USER_ROOT_ADDRESS + 1), dword: 0 },
            UserData { index: 5, slot: 4, root: RootType::Constants, dword: 9 },
            UserData { index: 6, slot: 7, root: RootType::Table, dword: 0 },
        ];
        let mut root = RootArgs::default();
        root.0.insert(2, RootArg::Table(0xd_0000_0000));
        root.0.insert(4, RootArg::Constants(vec![11, 22]));
        root.0.insert(7, RootArg::Table(0xe_0000_0000));
        root.0.insert(9, RootArg::View(RootView::Shader, 0xd_1234_5678));
        let data = user_data(&ps, &root, &[(7, 3 * 16), (2, 40 * 32)]).unwrap();
        // A multiple of four dwords, as the shader declares its buffer.
        assert_eq!(data, vec![40 * 32, 22, 0, 0, 0xd, 0, 3 * 16, 0]);
    }

    #[test]
    fn what_cannot_be_filled_is_refused_by_name() {
        let mut ps = shader(HwStage::Ps);
        ps.user_data = vec![UserData { index: 0, slot: 2, root: RootType::Table, dword: 0 }];
        let mut root = RootArgs::default();
        assert_eq!(user_data(&ps, &root, &[]), Err(LayoutError::NotATable { slot: 2, found: "nothing" }));
        root.0.insert(2, RootArg::Table(0x5000));
        assert_eq!(user_data(&ps, &root, &[(3, 0)]), Err(LayoutError::Unlisted(2)));
        ps.user_data[0].root = RootType::Descriptor;
        assert!(matches!(user_data(&ps, &root, &[]), Err(LayoutError::RootKind { slot: 2, .. })));
        let mut indexed = shader(HwStage::Vs);
        indexed.root_indexed_views.push(victory_shader::resource::RootIndexedView {
            table_slot: 0,
            constant_slot: 1,
            constant_dword: 0,
            byte_offset: 0,
            shift: 0,
        });
        assert_eq!(layout(&[indexed]), Err(LayoutError::RootIndexedViews(HwStage::Vs)));
    }
}
