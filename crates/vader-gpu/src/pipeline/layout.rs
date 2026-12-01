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

use victory_shader::emit::{HostShader, StaticSampler};
use victory_shader::{HwStage, RootType};

use crate::command::RootView;
use crate::graph::{RootArg, RootArgs};

/// One root parameter of the host's root signature, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Param {
    /// The stage's user data: a constant buffer at `b0, space 0`, visible
    /// to that stage only.
    UserData(HwStage),
    /// A root view at register `index` of space 1, visible to all stages.
    View(RootView, u8),
}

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
    #[error("root parameter {slot} feeds user data as {root:?}, which is not written")]
    RootKind { slot: u8, root: RootType },
    #[error("root parameter {slot} is a descriptor table but the title set {found}")]
    NotATable { slot: u8, found: &'static str },
    #[error("root parameter {slot} is a table whose handle {handle:#x} lies in neither bound heap")]
    HandleOutsideHeaps { slot: u8, handle: u64 },
}

/// The root layout the translated `stages` of one pipeline need.
pub fn layout(stages: &[HostShader]) -> Result<RootLayout, LayoutError> {
    let mut out = RootLayout::default();
    let mut views: Vec<(RootView, u8)> = Vec::new();
    for shader in stages {
        if !shader.root_indexed_views.is_empty() {
            return Err(LayoutError::RootIndexedViews(shader.stage));
        }
        if shader.user_data_dwords() > 0 {
            out.params.push(Param::UserData(shader.stage));
        }
        let kinds = [
            (RootView::Constants, &shader.root_cbvs),
            (RootView::Shader, &shader.root_srvs),
            (RootView::Unordered, &shader.root_uavs),
        ];
        for (kind, indices) in kinds {
            for &index in indices {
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
    Ok(out)
}

/// The descriptor heaps bound at a draw: where their slots start and how
/// many bytes of slots they have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Heaps {
    pub views: Option<(u64, u64)>,
    pub samplers: Option<(u64, u64)>,
}

impl Heaps {
    /// A handle's byte offset in the heap it lies in. The console's
    /// shader adds this to the heap's base; slots are 32 and 16 bytes, so
    /// the offset is the slot index in the units the code expects.
    fn offset(&self, handle: u64) -> Option<u32> {
        [self.views, self.samplers]
            .into_iter()
            .flatten()
            .find(|&(start, len)| handle >= start && handle - start < len)
            .map(|(start, _)| (handle - start) as u32)
    }
}

/// The user data of `shader` for one draw: each dword from the root
/// argument the shader says it comes from. A constant the title never set
/// reads as zero.
pub fn user_data(shader: &HostShader, root: &RootArgs, heaps: Heaps) -> Result<Vec<u32>, LayoutError> {
    let mut data = vec![0u32; shader.user_data_dwords() as usize];
    for entry in &shader.user_data {
        let argument = root.0.get(&u32::from(entry.slot));
        let value = match (entry.root, argument) {
            (RootType::Constants, Some(RootArg::Constants(words))) => {
                words.get(entry.dword as usize).copied().unwrap_or(0)
            }
            (RootType::Constants, _) => 0,
            (RootType::Table, Some(&RootArg::Table(handle))) => heaps
                .offset(handle)
                .ok_or(LayoutError::HandleOutsideHeaps { slot: entry.slot, handle })?,
            (RootType::Table, other) => {
                let found = match other {
                    None => "nothing",
                    Some(RootArg::Constants(_)) => "constants",
                    Some(RootArg::View(..)) => "a root view",
                    Some(RootArg::Table(_)) => unreachable!("matched above"),
                };
                return Err(LayoutError::NotATable { slot: entry.slot, found });
            }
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
        ps.user_data = vec![UserData { index: 0, slot: 0, root: RootType::Table, dword: 0 }];
        ps.root_cbvs = vec![3];
        ps.static_samplers = vec![sampler(0x15), sampler(0)];
        let layout = layout(&[vs, ps]).unwrap();
        assert_eq!(
            layout.params,
            vec![
                Param::UserData(HwStage::Vs),
                Param::UserData(HwStage::Ps),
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
    fn user_data_takes_constants_and_table_offsets_from_the_titles_arguments() {
        let mut ps = shader(HwStage::Ps);
        ps.user_data = vec![
            UserData { index: 0, slot: 2, root: RootType::Table, dword: 0 },
            UserData { index: 1, slot: 4, root: RootType::Constants, dword: 1 },
            UserData { index: 5, slot: 4, root: RootType::Constants, dword: 9 },
            UserData { index: 6, slot: 7, root: RootType::Table, dword: 0 },
        ];
        let mut root = RootArgs::default();
        root.0.insert(2, RootArg::Table(0xd_0000_0000 + 40 * 32));
        root.0.insert(4, RootArg::Constants(vec![11, 22]));
        root.0.insert(7, RootArg::Table(0xe_0000_0000 + 3 * 16));
        let heaps = Heaps { views: Some((0xd_0000_0000, 1000 * 32)), samplers: Some((0xe_0000_0000, 64 * 16)) };
        let data = user_data(&ps, &root, heaps).unwrap();
        // A multiple of four dwords, as the shader declares its buffer.
        assert_eq!(data, vec![40 * 32, 22, 0, 0, 0, 0, 3 * 16, 0]);
    }

    #[test]
    fn what_cannot_be_filled_is_refused_by_name() {
        let mut ps = shader(HwStage::Ps);
        ps.user_data = vec![UserData { index: 0, slot: 2, root: RootType::Table, dword: 0 }];
        let mut root = RootArgs::default();
        assert_eq!(
            user_data(&ps, &root, Heaps::default()),
            Err(LayoutError::NotATable { slot: 2, found: "nothing" })
        );
        root.0.insert(2, RootArg::Table(0x5000));
        assert_eq!(
            user_data(&ps, &root, Heaps { views: Some((0x9000, 64)), samplers: None }),
            Err(LayoutError::HandleOutsideHeaps { slot: 2, handle: 0x5000 })
        );
        ps.user_data[0].root = RootType::Descriptor;
        assert!(matches!(user_data(&ps, &root, Heaps::default()), Err(LayoutError::RootKind { slot: 2, .. })));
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
