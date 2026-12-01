//! The descriptors a console program reads, by root parameter.
//!
//! Forced by the host: a shader-visible heap holds fewer slots than the
//! title's view heap (1,245,184; the host takes 1,000,000), and a slot the
//! title rewrites for the next frame may still be read by the last one's
//! draws. So the host gets its own bounded heap, filled for each draw from
//! the tables the draw names. For that it must know which descriptors of a
//! table a program reads: the console compiler lists them in the container
//! (`victory_shader::native`, `UsedResource`).
//!
//! Three things the list does not cover are found by tracing the program
//! and refused by name, because the host cannot tell from the draw which
//! descriptors they read: a table indexed by a value the shader computes,
//! and the whole view or sampler heap indexed directly.

use victory_shader::{Container, FourCC, HwStage, NativeProgram, ResourceType, RootType, native_programs, resource, spill, structure};

/// Dwords of a view's slot and of a sampler's slot.
const VIEW_DWORDS: u32 = 8;
const SAMPLER_DWORDS: u32 = 4;
/// The longest table the host copies for a draw.
pub const MOST: u32 = 1024;

/// One descriptor a program reads of a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Entry {
    /// The slot, counted from the table's first.
    pub index: u32,
    pub kind: ResourceType,
    /// The element stride the program reads a buffer with (0: none).
    pub stride: u32,
}

/// The part of one root parameter's table a program reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    /// The title's root parameter index.
    pub slot: u8,
    pub samplers: bool,
    /// In slot order, each slot once.
    pub entries: Vec<Entry>,
    /// Slots to copy: up to the last entry.
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TableError {
    #[error("the container holds no program to read tables from: {0}")]
    NoProgram(String),
    #[error("the program picks descriptors from the whole {0} heap, which this host's bounded heap does not hold")]
    WholeHeap(&'static str),
    #[error("the program indexes the table in root parameter {0} by a value it computes")]
    Computed(u8),
    #[error("root parameter {slot}: descriptor at dword {dword} is not on a slot")]
    Misplaced { slot: u8, dword: u32 },
    #[error("root parameter {slot}: {count} slots, more than the {MOST} the host copies for a draw")]
    TooLong { slot: u8, count: u32 },
    #[error("root parameter {0} holds views and samplers in one table")]
    Mixed(u8),
}

/// The tables `native` reads, from the container's list alone.
fn listed(native: &NativeProgram) -> Result<Vec<Table>, TableError> {
    let mut tables: Vec<Table> = Vec::new();
    for used in &native.used {
        match used.root {
            RootType::Table => {}
            RootType::ResourceHeap => return Err(TableError::WholeHeap("view")),
            RootType::SamplerHeap => return Err(TableError::WholeHeap("sampler")),
            _ => continue,
        }
        let samplers = used.kind == ResourceType::Sampler;
        let dwords = if samplers { SAMPLER_DWORDS } else { VIEW_DWORDS };
        if !used.table_offset_dwords.is_multiple_of(dwords) {
            return Err(TableError::Misplaced { slot: used.slot, dword: used.table_offset_dwords });
        }
        let entry = Entry { index: used.table_offset_dwords / dwords, kind: used.kind, stride: used.stride };
        match tables.iter_mut().find(|t| t.slot == used.slot) {
            Some(table) if table.samplers != samplers => return Err(TableError::Mixed(used.slot)),
            Some(table) => {
                if !table.entries.iter().any(|e| e.index == entry.index) {
                    table.entries.push(entry);
                }
            }
            None => tables.push(Table { slot: used.slot, samplers, entries: vec![entry], count: 0 }),
        }
    }
    for table in &mut tables {
        table.entries.sort_by_key(|e| e.index);
        table.count = table.entries.last().map_or(0, |e| e.index + 1);
        if table.count > MOST {
            return Err(TableError::TooLong { slot: table.slot, count: table.count });
        }
    }
    tables.sort_by_key(|t| t.slot);
    Ok(tables)
}

/// Refuses a program that reads descriptors at addresses it computes.
fn refuse_computed(native: &NativeProgram) -> Result<(), TableError> {
    let traced = |e: victory_shader::ShaderError| TableError::NoProgram(e.to_string());
    let program = spill::build(native).map_err(traced)?;
    let structured = structure::structure(&program).ok();
    let found = resource::track(&program, &native.layout, native.stage, structured.as_ref()).map_err(traced)?;
    for (_, address) in &found.scalar {
        let Some(param) = native.layout.get(address.param) else {
            continue;
        };
        match param.root {
            RootType::ResourceHeap => return Err(TableError::WholeHeap("view")),
            RootType::SamplerHeap => return Err(TableError::WholeHeap("sampler")),
            RootType::Table if address.dynamic.is_some() => return Err(TableError::Computed(param.slot)),
            _ => {}
        }
    }
    Ok(())
}

/// The program of `stage` in `container`.
fn native(container: &[u8], stage: HwStage) -> Result<NativeProgram, TableError> {
    let missing = |why: String| TableError::NoProgram(why);
    let parsed = Container::parse(container).map_err(|e| missing(e.to_string()))?;
    let part = parsed
        .part(FourCC::DXIL)
        .or(parsed.part(FourCC::ACCC))
        .ok_or_else(|| missing("no DXIL part".to_owned()))?;
    native_programs(part.data)
        .map_err(|e| missing(e.to_string()))?
        .into_iter()
        .find(|p| p.stage == stage)
        .ok_or_else(|| missing(format!("no {stage:?} program")))
}

/// The tables the program of `stage` in `container` reads.
pub fn of_container(container: &[u8], stage: HwStage) -> Result<Vec<Table>, TableError> {
    let native = native(container, stage)?;
    let tables = listed(&native)?;
    refuse_computed(&native)?;
    Ok(tables)
}

/// The tables a compute program lists, whether or not it translates: what
/// a dispatch that is refused was to write.
pub fn listed_by_compute(container: &[u8]) -> Result<Vec<Table>, TableError> {
    listed(&native(container, HwStage::Cs)?)
}

/// The threads of a compute program's group.
pub fn group(container: &[u8]) -> Option<[u32; 3]> {
    match native(container, HwStage::Cs).ok()?.io {
        victory_shader::native::StageIo::Cs(io) => Some(io.threads),
        _ => None,
    }
}

/// The groups of `size` threads that hold `threads`.
pub fn groups(threads: [u32; 3], size: [u32; 3]) -> [u32; 3] {
    std::array::from_fn(|i| threads[i].div_ceil(size[i].max(1)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use victory_shader::UsedResource;

    fn used(root: RootType, kind: ResourceType, slot: u8, dword: u32) -> UsedResource {
        let dwords = if kind == ResourceType::Sampler { 4 } else { 8 };
        UsedResource { kind, root, table_offset_dwords: dword, lower_bound: 0, stride: 0, dwords, user_data: 0, slot }
    }

    fn program(used: Vec<UsedResource>) -> NativeProgram {
        NativeProgram {
            stage: HwStage::Ps,
            wave64: true,
            vgprs: 4,
            layout: Vec::new(),
            used,
            io: victory_shader::native::StageIo::None,
            code: Vec::new(),
        }
    }

    #[test]
    fn the_containers_list_gives_each_table_up_to_its_last_slot() {
        let program = program(vec![
            used(RootType::Table, ResourceType::Srv, 2, 24),
            used(RootType::Table, ResourceType::Cbv, 2, 0),
            used(RootType::Table, ResourceType::Srv, 2, 24),
            used(RootType::Table, ResourceType::Sampler, 1, 8),
            used(RootType::Constants, ResourceType::Cbv, 5, 0),
            used(RootType::Descriptor, ResourceType::Cbv, 6, 0),
        ]);
        let tables = listed(&program).unwrap();
        assert_eq!(tables.len(), 2);
        assert_eq!((tables[0].slot, tables[0].samplers, tables[0].count), (1, true, 3));
        assert_eq!((tables[1].slot, tables[1].samplers, tables[1].count), (2, false, 4));
        let kinds: Vec<(u32, ResourceType)> = tables[1].entries.iter().map(|e| (e.index, e.kind)).collect();
        assert_eq!(kinds, vec![(0, ResourceType::Cbv), (3, ResourceType::Srv)]);
    }

    #[test]
    fn what_the_bounded_heap_cannot_hold_is_refused_by_name() {
        let one = |u| listed(&program(vec![u]));
        assert_eq!(one(used(RootType::ResourceHeap, ResourceType::Srv, 0, 0)), Err(TableError::WholeHeap("view")));
        assert_eq!(one(used(RootType::SamplerHeap, ResourceType::Sampler, 0, 0)), Err(TableError::WholeHeap("sampler")));
        assert_eq!(one(used(RootType::Table, ResourceType::Srv, 3, 4)), Err(TableError::Misplaced { slot: 3, dword: 4 }));
        assert_eq!(
            one(used(RootType::Table, ResourceType::Srv, 3, 8 * MOST)),
            Err(TableError::TooLong { slot: 3, count: MOST + 1 })
        );
        let mixed = vec![
            used(RootType::Table, ResourceType::Srv, 3, 0),
            used(RootType::Table, ResourceType::Sampler, 3, 8),
        ];
        assert_eq!(listed(&program(mixed)), Err(TableError::Mixed(3)));
    }

    #[test]
    fn threads_are_counted_in_whole_groups() {
        assert_eq!(groups([8847, 1, 1], [64, 1, 1]), [139, 1, 1]);
        assert_eq!(groups([0, 12, 9], [64, 4, 4]), [0, 3, 3]);
        assert_eq!(group(&[0; 8]), None);
        assert!(listed_by_compute(&[0; 8]).is_err());
    }

    #[test]
    fn bytes_that_are_no_container_say_so() {
        assert!(matches!(of_container(&[1, 2, 3], HwStage::Vs), Err(TableError::NoProgram(_))));
    }
}
