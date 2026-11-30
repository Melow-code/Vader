//! Review of work/neo-memory: which form of a pixel program a pipeline is
//! made with, on the card.
use std::sync::{Arc, OnceLock};

use super::*;
use crate::feedback::review_mem::{SWITCHES, alive, child, here};

const VS: &str = "float4 main(uint i : SV_VertexID) : SV_Position {
    float2 p = float2((i << 1) & 2, i & 2);
    return float4(p * 2.0 - 1.0, 0.5, 1.0);
}";
const EARLY: &str = "[earlydepthstencil] float4 main() : SV_Target { return 1; }";
const LATE: &str = "float4 main() : SV_Target { return 0.5; }";
const MASKED: &str = "float4 main() : SV_Target { discard; return 0.25; }";
const MASKED_LATE: &str = "float4 main() : SV_Target { discard; return 0.125; }";

fn compiled(src: &str, profile: &str) -> Option<Vec<u8>> {
    let dxc = victory_shader::emit::validator::Validator::default_path()?.with_file_name("dxc.exe");
    if !dxc.exists() {
        eprintln!("REVIEW-SKIP: no dxc.exe");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let (hlsl, out) = (dir.path().join("a.hlsl"), dir.path().join("a.dxil"));
    std::fs::write(&hlsl, src).unwrap();
    let args = ["-nologo", "-T", profile, "-E", "main", "-Fo"];
    assert!(std::process::Command::new(dxc).args(args).arg(&out).arg(&hlsl).status().unwrap().success());
    Some(std::fs::read(out).unwrap())
}

fn translated(stage: victory_shader::HwStage, dxil: Vec<u8>) -> Translated {
    Translated {
        mesh_requires_link: false,
        dxil: dxil.into(),
        host: victory_shader::emit::HostShader {
            stage,
            dxil: vec![],
            user_data: vec![],
            samplers: vec![],
            static_samplers: vec![],
            root_cbvs: vec![],
            root_srvs: vec![],
            root_uavs: vec![],
            root_indexed_views: vec![],
        },
        threads: None,
        used: vec![],
        tables: crate::draw::TablePlan::new(&[], &[]),
        stores: false,
        stores_by_address: false,
        picks: Default::default(),
    }
}

/// A program already translated to `dxil`.
fn program(stage: &'static str, dxil: Vec<u8>, as_: victory_shader::HwStage) -> Arc<Shader> {
    Arc::new(Shader {
        stage,
        hash: "0123456789abcdef".into(),
        container: vec![1, 2, 3].into(),
        late: OnceLock::new(),
        is_late: false,
        ambient: None,
        mirror: None,
        translated: OnceLock::from(Some(translated(as_, dxil))),
        masked: false,
        masked_twin: OnceLock::new(),
    })
}

/// The pixel program of the pipeline made of `shaders` under `g`.
fn pixel_of(shaders: &[Arc<Shader>], g: &GraphicsState) -> (bool, bool, Vec<u8>) {
    let p = HostPipeline::new(shaders, Some(g)).expect("a pipeline");
    let ps = &p.stages[1].shader;
    (ps.masked, ps.is_late, p.stages[1].translated().dxil.to_vec())
}

#[test]
#[ignore = "run by its parent, in a process of its own"]
fn choice_child() {
    if !here() {
        return;
    }
    use victory_shader::HwStage::{Ps, Vs};
    let on = std::env::var("VICTORY_REVIEW_WANT").unwrap() == "1";
    assert_eq!(crate::feedback::on(), on);
    let (Some(vs), Some(early), Some(late), Some(masked), Some(masked_late)) = (
        compiled(VS, "vs_6_5"),
        compiled(EARLY, "ps_6_5"),
        compiled(LATE, "ps_6_5"),
        compiled(MASKED, "ps_6_5"),
        compiled(MASKED_LATE, "ps_6_5"),
    ) else {
        return;
    };
    let vertex = program("vertex", vs, Vs);
    // The four forms, each with a translation of its own.
    let form = |s: &Arc<Shader>, dxil: &[u8]| {
        let _ = s.translated.set(Some(translated(Ps, dxil.to_vec())));
    };
    let ps = program("pixel", early.clone(), Ps);
    form(ps.late(), &late);
    let twin = ps.masked();
    form(&twin, &masked);
    form(twin.late(), &masked_late);
    assert!(Arc::ptr_eq(ps.late(), ps.late()) && Arc::ptr_eq(&ps.masked(), &twin), "made once");
    // What identifies them: the masked ones by name, the late ones by code.
    assert_eq!(ps.late().hash, ps.hash);
    assert_eq!((twin.hash.as_str(), twin.late().hash.as_str()), ("0123456789abcdef-mask", "0123456789abcdef-mask"));
    assert!(twin.late().masked && twin.late().is_late && !twin.is_late && !ps.late().masked && ps.late().is_late);
    assert_eq!(twin.late().container, ps.container);

    let state = |alpha: bool, mask: u32, samples: u32| {
        let mut g = GraphicsState {
            depth_format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_D32_FLOAT,
            ..Default::default()
        };
        g.targets.NumRenderTargets = 1;
        g.targets.RTFormats[0] = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;
        g.topology = D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
        g.samples.Count = samples;
        g.blend.AlphaToCoverageEnable = alpha.into();
        g.sample_mask = mask;
        g
    };
    let plain = [vertex.clone(), ps.clone()];
    let under = [vertex, twin];
    for (g, lately) in [
        (state(false, u32::MAX, 1), false),
        (state(false, 1, 1), false),
        (state(false, 0xf, 4), false),
        (state(true, u32::MAX, 4), true),
        (state(false, 5, 4), true),
        (state(false, 0xe, 4), true),
        (state(false, 0, 1), true),
    ] {
        let lately = lately && on;
        let what = format!("{}, on {on}", g.describe());
        assert_eq!(pixel_of(&plain, &g), (false, lately, if lately { late.clone() } else { early.clone() }), "{what}");
        assert_eq!(pixel_of(&under, &g), (true, lately, if lately { masked_late.clone() } else { masked.clone() }), "{what}, masked");
    }
    alive();
    eprintln!("REVIEW: the pixel forms of 14 pipelines, on {on}");
}

#[test]
fn a_pipeline_takes_the_form_its_state_allows() {
    let mut all = SWITCHES.to_vec();
    all.push(("VICTORY_REVIEW_WANT", "1"));
    let (ok, text) = child("pipeline::host::review_mem::choice_child", &all);
    assert!(ok, "{text}");
    let (ok, text) = child("pipeline::host::review_mem::choice_child", &[("VICTORY_REVIEW_WANT", "0")]);
    assert!(ok, "{text}");
}

/// Each form is translated as itself and by itself: the thread's setting is
/// over after it, whatever the translation did.
#[test]
fn a_late_form_is_translated_late_and_leaves_the_thread_as_it_was() {
    std::thread::spawn(|| {
        let mut ps = Arc::into_inner(program("pixel", vec![], victory_shader::HwStage::Ps)).unwrap();
        ps.translated = OnceLock::new();
        let ps = Arc::new(ps);
        assert!(ps.late().translated().is_none(), "no container");
        assert!(!victory_shader::emit::is_late_depth());
        assert!(ps.masked().late().translated().is_none());
        assert!(!victory_shader::emit::is_late_depth());
    })
    .join()
    .unwrap();
}
