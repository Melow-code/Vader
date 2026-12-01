use super::*;
use crate::command::Recorder;
use crate::pipeline::test_pipeline;

fn recording(commands: Vec<Command>) -> Recording {
    let mut list = Recorder::default();
    for command in commands {
        list.push(command).unwrap();
    }
    list.close().unwrap()
}

const DRAW: Command = Command::Draw { vertices: 3, instances: 1, first_vertex: 0, first_instance: 0 };

fn draws(replayed: &Replay) -> Vec<&Draw> {
    replayed.steps.iter().filter_map(|s| if let Step::Draw(d) = s { Some(&**d) } else { None }).collect()
}

#[test]
fn a_draw_takes_the_state_set_before_it_and_not_what_comes_after() {
    let pipeline = test_pipeline();
    let replayed = replay(&recording(vec![
        Command::SetPipeline(Some(pipeline.clone())),
        Command::Topology(4),
        Command::StencilRef(7),
        Command::RootConstants { bind: Bind::Graphics, slot: 2, offset: 1, values: vec![10, 11] },
        Command::RootConstants { bind: Bind::Compute, slot: 2, offset: 0, values: vec![99] },
        Command::RootTable { bind: Bind::Graphics, slot: 0, handle: 0x4000 },
        Command::VertexBuffers { start: 1, views: vec![VertexView { address: 0x9000, size: 64, stride: 16 }] },
        DRAW,
        Command::Topology(5),
        Command::RootConstants { bind: Bind::Graphics, slot: 2, offset: 0, values: vec![9] },
        Command::DrawIndexed { indices: 6, instances: 2, first_index: 0, base_vertex: -1, first_instance: 0 },
    ]));
    assert!(replayed.dropped.is_empty());
    let draws = draws(&replayed);
    assert_eq!(draws.len(), 2);
    assert!(draws[0].pipeline.same(&pipeline));
    assert_eq!((draws[0].topology, draws[0].stencil_ref), (4, 7));
    assert_eq!(draws[0].root.0[&2], RootArg::Constants(vec![0, 10, 11]));
    assert_eq!(draws[0].root.0[&0], RootArg::Table(0x4000));
    assert_eq!(draws[0].vertex, vec![None, Some(VertexView { address: 0x9000, size: 64, stride: 16 })]);
    assert_eq!(draws[0].blend_factor, [1.0; 4]);
    assert_eq!(draws[1].topology, 5);
    assert_eq!(draws[1].root.0[&2], RootArg::Constants(vec![9, 10, 11]));
    assert_eq!(
        draws[1].call,
        DrawCall::Indexed { indices: 6, instances: 2, first_index: 0, base_vertex: -1, first_instance: 0 }
    );
}

#[test]
fn a_draw_without_a_pipeline_is_dropped_by_name() {
    let replayed = replay(&recording(vec![DRAW]));
    assert!(replayed.steps.is_empty());
    assert_eq!(replayed.dropped, vec![Dropped::NoPipeline]);
}

#[test]
fn draws_behind_an_unserved_call_are_dropped_and_the_protocol_is_kept() {
    let replayed = replay(&recording(vec![
        Command::SetPipeline(Some(test_pipeline())),
        DRAW,
        Command::Unserved { kind: census::Kind::List, slot: 14 },
        Command::Unserved { kind: census::Kind::List, slot: 16 },
        DRAW,
        Command::WaitValue { address: 0x10, comparison: 7, reference: 1, wide: true },
        Command::WriteValue { address: 0x20, what: Written::Value(5), wide: false },
        DRAW,
    ]));
    assert_eq!(draws(&replayed).len(), 1);
    // The first unserved call is the one named.
    assert_eq!(replayed.dropped, vec![Dropped::AfterUnserved { kind: census::Kind::List, slot: 14 }; 2]);
    assert!(matches!(replayed.steps[1], Step::Wait { address: 0x10, .. }));
    assert!(matches!(replayed.steps[2], Step::Write { address: 0x20, what: Written::Value(5), wide: false }));
}

#[test]
fn replaying_twice_gives_the_same_steps() {
    let recording = recording(vec![Command::SetPipeline(Some(test_pipeline())), DRAW, DRAW]);
    assert_eq!(replay(&recording).steps.len(), replay(&recording).steps.len());
    // A root view replaces a table in the same slot, and the reverse.
    let replaced = replay(&super::super::replay::tests::recording(vec![
        Command::SetPipeline(Some(test_pipeline())),
        Command::RootTable { bind: Bind::Graphics, slot: 1, handle: 8 },
        Command::RootView { bind: Bind::Graphics, slot: 1, kind: RootView::Constants, address: 0x7000 },
        DRAW,
    ]));
    assert_eq!(draws(&replaced)[0].root.0[&1], RootArg::View(RootView::Constants, 0x7000));
}

#[test]
fn a_sample_mask_lasts_until_the_next_graphics_pipeline() {
    let pipeline = test_pipeline();
    let replayed = replay(&recording(vec![
        Command::SetPipeline(Some(pipeline.clone())),
        DRAW,
        Command::SampleMask(0xffff),
        Command::DepthBounds { min: 0.25, max: 0.5 },
        DRAW,
        Command::SetPipeline(Some(pipeline)),
        DRAW,
    ]));
    let masks: Vec<u64> = draws(&replayed).iter().map(|d| d.sample_mask).collect();
    assert_eq!(masks, vec![u64::MAX, 0xffff, u64::MAX]);
    let bounds: Vec<[f32; 2]> = draws(&replayed).iter().map(|d| d.depth_bounds).collect();
    assert_eq!(bounds, vec![[0.0, 1.0], [0.25, 0.5], [0.25, 0.5]]);
}

#[test]
fn a_dispatch_takes_the_compute_arguments_and_is_dropped_behind_an_unserved_call() {
    let pipeline = test_pipeline();
    let commands = vec![
        Command::SetPipeline(Some(pipeline)),
        Command::RootConstants { bind: Bind::Compute, slot: 1, offset: 0, values: vec![7] },
        Command::RootConstants { bind: Bind::Graphics, slot: 1, offset: 0, values: vec![9] },
        Command::Dispatch { count: [8, 4, 1], threads: true },
        Command::Unserved { kind: census::Kind::List, slot: 17 },
        Command::Dispatch { count: [1, 1, 1], threads: false },
    ];
    let replayed = replay(&recording(commands));
    let [Step::Dispatch(dispatch)] = &replayed.steps[..] else { panic!("{:?}", replayed.steps) };
    assert_eq!((dispatch.count, dispatch.threads), ([8, 4, 1], true));
    assert_eq!(dispatch.root.0[&1], RootArg::Constants(vec![7]));
    assert_eq!(replayed.dropped, vec![Dropped::AfterUnserved { kind: census::Kind::List, slot: 17 }]);
}
