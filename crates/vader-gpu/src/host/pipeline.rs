//! The host's pipelines for the title's, made at the first draw that uses
//! one and said once, with the reason when there is none.
//!
//! Forced by the title: one of its pipelines can be drawn with a topology
//! of another kind than its description names (rectangles of a pipeline
//! made for triangles, or a pipeline that names no type), and the host
//! fixes the type and the geometry stage when the pipeline is made. So a
//! title pipeline has a host pipeline for each [`Variant`] it is drawn
//! with; nearly always one.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

use super::d3d;
use crate::pipeline::{Pipeline, Stage, state};

/// What of a draw is fixed in the host's pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Variant {
    /// Rectangle lists: a geometry stage completes each rectangle.
    pub rectangles: bool,
    /// The topology type (1 points, 2 lines, 3 triangles).
    pub kind: u32,
}

type Made = Result<Arc<d3d::Pipeline>, Arc<str>>;

/// The host's side of a title pipeline.
#[derive(Default)]
pub struct PipelineSlot {
    made: Mutex<BTreeMap<Variant, Made>>,
    compute: OnceLock<Made>,
}

/// The host pipeline of `pipeline` for `variant`, made now if it is not
/// yet. The reason it cannot be made is kept and given every time.
pub fn graphics(gpu: &d3d::Gpu, pipeline: &Pipeline, variant: Variant) -> Made {
    let mut made = pipeline.host.made.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(known) = made.get(&variant) {
        return known.clone();
    }
    let started = std::time::Instant::now();
    let result: Made = make(gpu, pipeline, variant).map(Arc::new).map_err(|why| {
        let why = format!("{}: {why}", pipeline.name());
        Arc::from(why.as_str())
    });
    say(pipeline, variant, &result, started.elapsed());
    made.insert(variant, result.clone());
    result
}

/// The host's compute pipeline of `pipeline`, as [`graphics`].
pub fn compute(gpu: &d3d::Gpu, pipeline: &Pipeline) -> Made {
    pipeline
        .host
        .compute
        .get_or_init(|| {
            let started = std::time::Instant::now();
            let made = || {
                let [only] = pipeline.shaders() else {
                    return Err("it is not one compute shader".to_owned());
                };
                if only.stage != Stage::Compute {
                    return Err(format!("a {} stage is dispatched", only.stage.name()));
                }
                let translated = pipeline.translated()?;
                let shader = translated.stages.first().ok_or("nothing was translated")?;
                gpu.compute(&translated.layout, &shader.dxil)
            };
            let result: Made = made().map(Arc::new).map_err(|why| {
                let why = format!("{}: {why}", pipeline.name());
                Arc::from(why.as_str())
            });
            say(pipeline, Variant { rectangles: false, kind: 0 }, &result, started.elapsed());
            result
        })
        .clone()
}

fn make(gpu: &d3d::Gpu, pipeline: &Pipeline, variant: Variant) -> Result<d3d::Pipeline, String> {
    let title = pipeline.state().ok_or("it holds no graphics state")?;
    if let Some(other) = pipeline.shaders().iter().find(|s| !matches!(s.stage, Stage::Vertex | Stage::Pixel)) {
        return Err(format!("a {} stage is not written", other.stage.name()));
    }
    let translated = pipeline.translated()?;
    let state = state::host_state(title).map_err(|e| e.to_string())?;
    let stage = |stage| {
        let at = pipeline.shaders().iter().position(|s| s.stage == stage)?;
        translated.stages.get(at).map(|s| s.dxil.as_slice())
    };
    let vertex = stage(Stage::Vertex).ok_or("it has no vertex shader")?;
    let pixel = stage(Stage::Pixel);
    let geometry = if variant.rectangles {
        Some(victory_shader::emit::rect_list_gs(vertex, pixel).map_err(|e| format!("no rectangle stage: {e}"))?)
    } else {
        None
    };
    let shaders = d3d::Shaders { vertex, pixel, geometry: geometry.as_deref() };
    gpu.graphics(&translated.layout, &state, &shaders, pipeline.input(), variant.kind)
}

/// The one line of a pipeline's first bind: what it is and what came of it.
fn say(pipeline: &Pipeline, variant: Variant, result: &Made, took: std::time::Duration) {
    let programs = pipeline.name();
    let state = pipeline.state().map(state::host_state);
    let state = match &state {
        Some(Ok(state)) => state.text(),
        Some(Err(why)) => why.to_string(),
        None => "no graphics state".to_owned(),
    };
    let input: Vec<String> = pipeline
        .input()
        .iter()
        .map(|e| format!("{}{} f{} slot {} +{} {}", e.semantic, e.index, e.format, e.slot, e.offset, if e.per_instance { "instance" } else { "vertex" }))
        .collect();
    let input = input.join("; ");
    let reads = match pipeline.translated() {
        Ok(t) => t
            .stages
            .iter()
            .zip(&t.tables)
            .map(|(s, tables)| {
                let tables: Vec<String> =
                    tables.iter().map(|t| format!("slot {} {} of {}", t.slot, t.entries.len(), t.count)).collect();
                format!(
                    "{:?}: {} user dwords, tables [{}], root cbv {:?} srv {:?} uav {:?}, {} immediate samplers",
                    s.stage,
                    s.user_data_dwords(),
                    tables.join(", "),
                    s.root_cbvs,
                    s.root_srvs,
                    s.root_uavs,
                    s.static_samplers.len()
                )
            })
            .collect::<Vec<_>>()
            .join("; "),
        Err(why) => why.to_owned(),
    };
    match result {
        Ok(_) => tracing::info!(%programs, ?variant, %state, %input, %reads, ?took, "vader-gpu pipeline, first bind: made"),
        Err(why) => {
            tracing::error!(%programs, ?variant, %state, %input, %reads, %why, "vader-gpu pipeline, first bind: REFUSED (its draws are dropped)");
        }
    }
}
