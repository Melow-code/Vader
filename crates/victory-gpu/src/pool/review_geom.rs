//! Review of acea790f: who gets the aliasing barrier.
use super::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};

fn desc(width: u64) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: width,
        Height: width as u32,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    }
}

/// A texture cut from a block is told apart from one of its own, the asking
/// takes no reference (the piece would never be given back), and a list
/// with the barrier on the pooled one closes.
#[test]
fn pooled_textures_are_told_from_committed_ones() {
    let Some(host) = crate::host::host() else {
        eprintln!("no host GPU; skipped");
        return;
    };
    let d = desc(256);
    // SAFETY: a description in the host layout.
    let pooled = unsafe { texture(&host.device, &d, D3D12_RESOURCE_STATE_COPY_DEST) }.expect("a texture in a block");
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut committed: Option<ID3D12Resource> = None;
    // SAFETY: plain creation.
    unsafe {
        host.device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &d, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut committed)
            .unwrap();
    }
    let committed = committed.unwrap();
    let before = crate::host::references(&pooled);
    for _ in 0..1000 {
        assert!(is_pooled(&pooled));
        assert!(!is_pooled(&committed));
    }
    assert_eq!(crate::host::references(&pooled), before, "asking holds the texture");
    let list = host.new_list().unwrap();
    let aliasing = D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_ALIASING,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Aliasing: std::mem::ManuallyDrop::new(D3D12_RESOURCE_ALIASING_BARRIER {
                pResourceBefore: std::mem::ManuallyDrop::new(None),
                pResourceAfter: std::mem::ManuallyDrop::new(Some(pooled.clone())),
            }),
        },
    };
    // SAFETY: an open list of ours, a live placed texture.
    unsafe {
        list.list.ResourceBarrier(&[aliasing]);
        list.list.Close().expect("the barrier is legal on a placed texture");
    }
    let held = HELD.load(Ordering::Relaxed);
    assert!(held > 0);
}
