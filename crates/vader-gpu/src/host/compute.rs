//! One of the title's dispatches.
//!
//! Forced by the title: from its 157th frame on it makes one dispatch a
//! frame while its first screens show (`t011-a.log`: program
//! 052a2316a03b9ba1, 256 in frames 256 to 512), in a list whose draws must
//! not be lost over it. Dispatches that read tables and write textures run.
//! One that is refused leaves the textures it was to write stale
//! ([`super::draw::Stale`]): draws that read them are refused by name, and
//! no others.

use super::bind::Work;
use super::draw::Parts;
use super::{d3d, pipeline, textures};
use crate::descriptor::{self, View};
use crate::graph::barrier::{self, Need};
use crate::graph::{Dispatch, RootArg};
use crate::pipeline::tables;
use crate::resource;
use victory_shader::ResourceType;

impl Parts<'_> {
    /// Records `dispatch`, or says why it is dropped.
    pub fn dispatch(&mut self, work: &mut Work<'_>, dispatch: &Dispatch) -> Result<(), String> {
        let made = pipeline::compute(self.gpu, &dispatch.pipeline).map_err(|why| why.to_string())?;
        let translated = dispatch.pipeline.translated()?;
        let named = |why: String| format!("{}: {why}", dispatch.pipeline.name());
        let groups = match dispatch.threads {
            true => {
                let container = &dispatch.pipeline.shaders().first().ok_or("no shader")?.container;
                let size = tables::group(container).ok_or_else(|| named("its group's size is not known".to_owned()))?;
                tables::groups(dispatch.count, size)
            }
            false => dispatch.count,
        };
        if groups.iter().any(|&n| n > 65_535) {
            return Err(named(format!("{groups:?} groups, more than the host runs at once")));
        }
        let mut uses: Vec<(u64, Need)> = Vec::new();
        let words = self.user_data(work, &dispatch.root, translated, &mut uses).map_err(named)?;
        let views = self.root_views(work, &dispatch.root, translated).map_err(named)?;
        let joined = barrier::joined(&uses).map_err(|e| named(e.to_string()))?;
        if joined.iter().any(|(serial, need)| *need == Need::Read && self.stale.contains(serial)) {
            return Err(named("it reads a texture that a refused dispatch was to write".to_owned()));
        }
        let textures: Vec<(&d3d::Texture, Need)> = joined
            .iter()
            .filter_map(|&(serial, need)| Some((textures::of(self.gpu, work.kept(serial)?).ok()?, need)))
            .collect();
        work.recorder.needs(&textures);
        work.recorder.dispatch(&made, &words, &views, groups);
        for (serial, _) in joined.iter().filter(|(_, need)| *need == Need::Unordered) {
            self.stale.remove(serial);
        }
        work.counts.dispatches += 1;
        Ok(())
    }

    /// A dispatch was refused: the textures it was to write are stale.
    /// `false` if which those are is not known.
    pub fn leave_stale(&mut self, dispatch: &Dispatch) -> bool {
        let listed = dispatch.pipeline.shaders().first().map(|s| tables::listed_by_compute(&s.container));
        let Some(Ok(listed)) = listed else {
            return false;
        };
        for table in listed.iter().filter(|t| !t.samplers) {
            let Some(&RootArg::Table(handle)) = dispatch.root.0.get(&u32::from(table.slot)) else {
                continue;
            };
            let Ok(records) = descriptor::records(handle, table.count, 32) else {
                return false;
            };
            let views = descriptor::views(&records);
            for entry in table.entries.iter().filter(|e| e.kind == ResourceType::Uav) {
                if let Some(Some(View::Unordered { resource, .. })) = views.get(entry.index as usize)
                    && resource::find(*resource).is_some()
                {
                    self.stale.insert(*resource);
                }
            }
        }
        true
    }
}
