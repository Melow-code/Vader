# How the title makes a frame, and what it expects of the console

Written 2026-12-01 on tag `vader-0.1.1` (11e6e25c4). Reading only: no code was changed, no build
was made, the game was not run. Title build: Xbox Series package 1.0.2.1, Series X profile unless
said otherwise.

Documents cited at `vader-0.1.1` may no longer be in the tree; the tag has them.

**How to read it.** Every fact carries a mark and a source number from [section 8](#8-sources).

The machine-side view of the same runs (what Vader does, CPU clocks, seams) is in
[how-vader-works.md](how-vader-works.md); where the two overlap, section 9 says which number to use.

| Mark | Meaning |
|---|---|
| **M** | measured (by us, or by the named project on the named machine) |
| **C** | read in code, in a shader's translation or in the shipped data |
| **A** | an author's claim, not checked here |
| **D** | deduced here from marked facts |
| **U** | unknown |

"Card" means the PC's graphics card. "Our card" is the RTX 2080 Ti of the reference PC. A card time
of another project is for *its* card and *its* scene; never compare two of them directly.
**No console timing of any pass was found in any source. Every "cost on the console" is U.**

---

## 0. Summary (one page)

**What a frame is.** The title is a GPU-driven deferred renderer. Compute passes skin bodies, simulate
hair and particles, and cull meshlets; almost every draw is then an indirect mesh-shader draw of one
record (M [1][5][6]), filled by compute for the culled ones (D). Geometry is written into a G-buffer of five or six
targets with reverse depth (C, [3][11]). Light is put together by compute passes and by full-screen
tiled rectangles, one draw per material class (M/C, [8] 827). Indirect light comes from screen-space
probes plus a world irradiance cache; both, the reflections, the far shadows of the sun and the
shadows of lamps trace rays in ordinary compute shaders through the console's own tree format
(C, [2][12]). Fog, sky, hair, water, glass and particles follow; a temporal pass called TAA2 makes
the final picture (names C, order partly U).

**What it costs here.** Indoors our card needs about 78 ms for the title's lists in the one build that
times them (VIctory-NVIDIA v2026.11.30.03: the mean of ten windows of 256 frames, whole lists, section 1.4) and about
70 ms a frame in Vader 0.1.1, busy 97 % (M, [1]); Vader's own split of its card time is U.
Half of those 78 ms can be given a name in section 1.4; 19 % is in lists whose programs are not named;
31 % is below the meter's top 24. No list is above 6.2 ms except the geometry family: the frame is a
long tail, not one slow pass (M).

**What the title expects that a PC does not give.**

1. **One memory.** CPU address = GPU address. Both sides write the same buffers at any time. It asks
   for about 4 GB committed at fixed protections, a 6.2 GB page pool and a 0.7 GB page pool (the
   transient targets, C [4]) (M, [1]).
2. **Page tables it drives itself.** Streaming moves 64 KiB pages with a *queue* command, some 350 a
   second indoors while standing (M, [1]); textures keep only their small levels mapped (C, [4]).
3. **Several queues tied by values in memory.** One direct queue and at least four compute queues;
   lists start by waiting until a number in memory is reached, and other queues' lists write that
   number at the bottom of the pipe, *in the middle of a list* (M, [3][4][12]). About 27 such waits are
   met by work in flight in each of our frames (M, [1]). We run all of it on one DIRECT queue.
4. **Waves of 64.** 23,841 of 26,503 shaders are wave64, including all mesh and all vertex shaders (M,
   [3]). NVIDIA has 32.
5. **A bindless heap the CPU writes as plain bytes**, 32 bytes a view, and shaders index at will. We look at about
   385,000 slots a frame to find what changed (M, [1]).
6. **Every frame's indirect records are trusted.** The console validates nothing; garbage left by a
   dropped pass is a hung card here (C, [4]).

**What our picture lacks, by cause.** With the structure builder off every ray misses: about 1,550
builder commands a frame do not run and the hit-shading programs are left out (M, [1]). So probes
hold sky light indoors, reflections hold the sky, dust and glass hold the sky (C/M [2][5][10]). Two
ports measured white specks in rooms from exactly this and removed them by a bound on that volume
(`AMBIENT_ALPHA`, on and off in one run; M [5][10]). The specks of VIctory-NVIDIA in our n2/n3 are
very probably the same (D; `RESULTS.md` leaves them open).

**What we do not know and must.** The true order and overlap of passes on the console; which pass each
of our 230 lists is; what the CPU reads back and when; what the stream of page moves needs. Section 6
ranks these with the cheapest way to settle each. The single best next step costs one recorded frame:
`VICTORY_RECORD` on our card, then `victory replay <folder> --awake --loops 9 --timing detailed`, which
times every command by shader hash; the hashes become names offline (unknown 13).

---

## 1. One frame, from the title's side

### 1.1 Size of a frame

Medians over the protocol window (about 110 s, standing and turning indoors), Vader 0.1.1 runs a1, a2,
b1, b4 (M, [1]). One frame = one present.

| Quantity per frame | a1 | a2 | b1 | b4 |
|---|---:|---:|---:|---:|
| ms / fps | 69.8 / 14.4 | 70.5 / 14.2 | 75.6 / 13.2 | 72.5 / 13.8 |
| `draws/frame` (**counts every draw, mesh dispatch and every indirect execution, indirect dispatches included**: `list.rs` `count_draw`) | 7,884 | 8,127 | 8,748 | 8,356 |
| of these, indirect executions | 6,501 | 6,693 | 7,088 | 6,732 |
| mesh groups asked by them | 24,604 | 25,776 | 26,894 | 25,524 |
| mesh pipelines bound | 2,142 | 2,184 | 2,280 | 2,190 |
| list calls translated | 59,215 | 60,891 | 64,124 | 60,982 |
| the title's lists / submissions / presents | 235 / 41 / 1 | 232 / 41 / 1 | 233 / 41 / 1 | 231 / 40 / 1 |
| waits for memory values met by work in flight | 27.7 | 27.3 | 27.7 | 26.0 |
| fence signals set behind work in flight | 23.0 | 22.9 | 23.0 | 22.0 |
| builder stages not run (ray tracing off) | 1,483 | 1,564 | 1,571 | 1,579 |
| commands left out on purpose (hit shading and others; the frame line counts 974 indirect ones, the two counters are not the same) | 4,792 | 4,857 | 4,840 | 4,980 |

So direct draws and direct mesh dispatches are only about 1,400 a frame (D), and groups per indirect
execution are at least 3.8 on average (D; the executions include dispatches). Other projects see the same shape: 44,000-53,000 groups and
12,900 indirect executions on a waterside, "about four each" (M, [5]); 6,673 indirect mesh draws,
1,239 indirect and 1,713 direct dispatches, 2,564 draws, 1,064 indirect draws, 1,633 pipelines in one
recorded dorm frame (M, [6]). Direct dispatches are mostly tiny: 46 % run one group, 82 % can store to a
buffer (M, [5]).

Pipelines met from start to end of a2: 1,066 pixel, 992 compute, 770 mesh, 497 vertex programs at
first bind (M, [1]).

Loading differs: the postcard screen already asks for 11,800 draws (M, [1] `watch-p1`).

### 1.2 Sizes the passes work at

| What | Size / format | Mark, source |
|---|---|---|
| Output plane of the console | 3840x2160, R8G8B8A8 (one plane at boot) | M, [8] 841; C, [12] |
| Scene of the Series X profile, unpatched | targets of 2560x1440 | M, [8] 841, BareMetal/Mandy captures |
| Scene in **our** runs | 1080 to 1440 lines, output 2560x1440, title image patched (`1080p-to-1440p-sdr`); depth seen 1920x1080 / 1920x1088 | M, [1] |
| Series S profile | 1280x720 scene, 1920x1080 out; picks FidelityFX | A, [9]; M, [8] 810 |
| Scene depth | D32_FLOAT_S8X24_UINT (20) in 14,553 pipelines; D16_UNORM (55) 2,731; D32_FLOAT 139; code 118 (console D16S8) 969; none 7,079 | C, [12] pipeline-cache |
| Lit target | R16G16B16A16_FLOAT (10), scene size | M, [8] 810 |
| Sun shadow map | 1280x5120 depth (cascades, Series S profile frame) | M, [8] 827 |
| Other shadow depth, our run | 56 R16_TYPELESS textures with unordered access: 256x256 (21), 512x512 (21), 128x128 (5), 1024x1024 (4), 768x768 (2), 2048x2048 (2), one more; some arrays of 3 or 6 | M, [1] a2 |
| Lamp shadow masks | two 2048x1824 R8_UINT atlases + one 7680x90 R32_UINT list (Series S frame) | M, [8] 827 |
| Sun shadow mask | scene-size R8_UNORM, then 80x45 and 10x6 tile masks | M, [8] 827 |
| Reflections and transparents | half the picture's size | C, [2]; A, [10] |
| Probe / screen tiles | 160x90 (8x8 at 720p, 16x16 at 1440p) | M, [8] 810, 131 |
| HDR lists for grading | 33^3 identity tables read at a log-encoded colour | M, [5] |
| Aliased HDR formats | 59 views: R9G9B9E5 placed over R32_UINT textures the shaders write (eleven at 2560x1440, eight at 1280x720, a 2048x2048, cubes, atlases); 86 copies, 390 MiB a frame on a PC | M, [5] |

### 1.3 The passes

Order below is **D**: pieced together from three recorded frames (op numbers in [8] 827 = `#n`, list
numbers of 318 in [6] = `Ln`), and from which pass reads whose output. Recording order is not
execution order on the console (section 2). Two sources disagree on fog against lighting; see the note
after the table.

Columns: **Q** = queue (G = must be direct because it rasterises; ? = compute work, queue not recorded by
any source: no source maps a program to the title's queue). "Our card" = ms from section 1.4 where the
list is identified.

| # | Pass, and what it is for | Programs known (16-digit hash where known) | In → out | Count a frame | Q | Our card | Translated how; known faults |
|---|---|---|---|---|---|---|---|
| 1 | **Streaming, uploads, page moves** | `CopyPageMappingsBatchX` (queue call); DirectStorage → physical pages | archive → 64 KiB pages | 3,500-3,900 moves per 10 s | queue | — | Pages noted in books, host copies refreshed (section 3). C/M [1][4] |
| 2 | **Skinning** | `ped_skinning_cs:CS_PedStandardSkinning_*` 3a79195f, `bvh_skinning:CSComputeSkinningRigidVelocity` 8f9eb68d (41 programs prepare geometry *for the ray structures*), `GpuParticle*` emit from bodies | bone matrices + streams → skinned buffers | 227 dispatches in [6] | ? | U | Runs. One view over 174 MB is declared written: the old worst wait. M [4][6][7]. `bvh_skinning` costs a lot for nothing when rays are off: 23 of 128 ms on a 4 GB card, removing it changed no picture in one scene. M [8] 1278 |
| 3 | **Hair** (strands generated, not stored) | `smh_pose_*`, `smh_sim_*` (`CS_SolvePerVertConstraint`), `smh_gen_*:CS_InterpolateStrands`, `CS_VisHair`, `PS_HairStrandVBuffer`, `CS_HairTileClassify` bfad8c6743ac5977 | scalp guides → strand points → software and hardware strand raster | 10 dispatches of one solver | ? | U | One kernel per mask permutation. Folded wave64 form was wrong for tile classes, fixed. C [3] strand_grooms, M [4] |
| 4 | **Structure builder** (ray tracing) | 52 programs of `XboxBvhBuilder.dll`: batched builds (≤16), rehydrate, copy; e.g. caa78b8ca62bc3d6, 28918b7150a7aad5; `CS_InstanceRotationFixup` 969c1cef8b783b39 | packed static structures + skinned geometry → trees | about 50 bottom-level builds/refits, one top level of 1,800-2,989 instances; we drop 1,550 stages | ? | 0 (off) | Off by default. On: first cost on NVIDIA ("over half of the card's frame", RTX 4090). C/M [2][12][14] |
| 5 | **Meshlet and instance culling** | `CS_BatchCullMeshlets_ParaboloidShadows` 764ca63daec9c616, `CS_BatchCullPreSkinnedMeshlets` 87bf9e3f2bf2f052, `CS_Simple_BatchCull` 0452fc2d2e2fc4c3, `CS_BatchCullInitArgs` 9146291b38ea9ce1, 3b471c122be79b3e, fc5e66f8f873d3bb, 9f017d9011377efa, `CS_Tree_BatchCull`, `CS_CollectTriangles*` | instance buffers → **indirect records** and visible lists, picked by root constant from the heap | 13-26 dispatches of each of five programs | ? | 2.15 | wave64 on 32 lanes through "allocation idiom"; its stores are known at no bind. Indirect records are clamped by a pass of ours (220-1,150 passes a frame). M [5][6], [8] 553, 825 |
| 6 | **Depth / velocity and G-buffer** | mesh: `MS_VS_TransformD` b7a81f5b96f4ca93 + `PS_DeferredTextured` 43e24028d4a1faef; `MS_VS_TransformLit` da22b2adfd4f76d3 + `PS_TexturedDeferred`; `MSR_VS_TransformSkinD*` + `PS_Vehicle*Deferred`; `MSNC_VS_LinearDepthSkin` + `PS_LinearDepth*`; `PedTransform*` (304 draws) | meshlets → **6 targets** + depth; section 1.5 | thousands of indirect mesh draws | G | about 16.5 (lists that start with culling) | Mesh shaders translated, 4x groups on 32-lane cards. Peds' and vehicles' reflections and faces have open faults in several ports. M/C [3][6] |
| 7 | **Visibility-buffer particles/decals and material fix-up** | `PS_VfxVBuffer` (R32G32B32A32_UINT); 565cc0b38920b229 (fix-up), material passes 54bcc8478432ba15, 0c0380d9ec648626, f7fecc64e2b98ed5, d240837d597ce9d1, 738350c1a01b713a, a83a0864ccef9b67, 0ccc14877cbec21e, 1c8165626a581de4; `CS_ProjDecalReduceClassification_Scalarized` 1f1fbd86759b3da2, `CS_ProjDecalResolve_Scalarized` e4a9f58e3acfcf7b / `_Vectorized` c4183d3cbee28e8e, `CS_ProjDecalClassify` 0e90505eff274aa4; `CS_DefragHeap_*` 02384a60fda6f2d0 | G-buffer, depth → G-buffer patched by compute; 64K-entry buffer | ten named writers | ? | ≥0.6 (one list) | 02384a60 left out by us on purpose (moves VFX heap blocks; white blotches in the approximate forms). C/M [8] 810, [5], [1] |
| 8 | **Shadow maps**: sun cascades, paraboloid lamps, imposters | mesh "CascadeShadows" pipelines; `CS_BatchCullMeshlets_ParaboloidShadows`; `PS_ImposterShadow` | meshlets → depth | L163 (skinned cascades) | G | inside the geometry row or U | LESS depth, 960 pipelines with near/far clip off. C [12]; order from [6] |
| 9 | **Sun shadow mask, by tiles** | clear 0c028454b58543f0 (#1682) → count eae3498e6553afa8 (#1709) → lists b8f3f7979d6bbc50 (#1711) → distant ray shadows e8c962358d862e3f, afeea48bbb9913ad, a1b20bc47e3c9597, 17829ac71aab4e8d (#2023) → `CS_ShadowRenderTiledCascades*` 191ecaed66eea3b1, be6ce5d849d51127, 922e1d0ee1e19a85 (#2200) → reduce 5741294cf872ffb9, f11c3ddeaeb7d602 (#3510) | cascade depth → scene-size R8 mask → 80x45 → 10x6 | indirect, tile lists | ? | U | If any link is refused, every sunlit tile goes dark. Approximate wave forms gave staircase edges. M [8] 827, [4], [5] |
| 10 | **Lamp shadow masks, hair masks** | `CS_TraceShadowRays_Checkerboard` 559d9f0184e15fe3, `CS_GenerateShadowMasks_Checkerboard_NoHair` 5cf00dc39042edaf, `_HairOnly` 0a5ecfee6b79e13b, `CS_GenerateShadowMasks` bc76c37f9fa3672b, `..._SampleHairScreenSpace` 2889c21328c69e58, 888af37a584acf98, denoise 0ea6fac38d096770 | lamp shadow maps, light lists → 2048x1824 masks | one list, 5 pipelines here | ? | 2.2 | 5cf00dc3 alone 1.3-9.4 ms by scene in [7] (card not stated). 5 trace programs of this family do not translate (never created so far). M [7], C [2] |
| 11 | **Light binning** | `vs_spot_light_proxy_conservative` + `ps_light_proxy_conservative` 5ad3a82b (71 atomics, 34 loops), `CS_ClusterLightsWorldSpace` d3e5b737ea7cc150, `...IntensityBased` 55d2bce91ec9abcc, `CS_ComputeDerivedLightClusters`, light-tile buffer by dede4add85d1b300 (115,200 B = 160x90x8) | light proxies → tile/cluster lists | 450 groups | ? | in 0.6 | Approximate 64→32 forms give each half of a cell half of the lights. M [5], [8] 810 |
| 12 | **Material masks / class tiles** | `CS_GenerateMaterialMasks` f0c91b4d2578f5bf is used under two roles by its readers; `CS_MaterialTilesInitial` bad01f53f53248e5, class tiles fea2b7d3f17b504f | G-buffer → 10x6 class bits, depth "equal" test values | 160x90 groups | ? | U | [8] 810 calls f0c91b4d "deferred lighting"; the same author's later read ([8] 827) calls it "material mask". Use the later. |
| 13 | **Screen probes** (indirect diffuse) | `CS_ScreenProbes_ActivateRays` 39f0e9aeb156a61c (75-89 k instructions), `_EvaluateRayRequests_RayBinning` cb6adcc6da2613ff, `_GenerateRayBins` 66d8f8f6, `_GenerateShaderBins` ffdb43445541c981, trace `_TraceRays_RayBinning_BVH_Mixed_ShaderBinning_WithFar` f22a76fcb967ee59, hit shading `CS_RaytracingResolve_*` (hundreds of variants), miss `CS_ScreenProbe_RayMiss`, `_RadianceSpatialFilter`, `_PrefilterRadianceMips` 17e73620, `_TemporalResolve_ReflectiveCaustics` 34fb51b8a0312e82 | depth, normals, screen radiance `CS_CacheScreenSpaceRadiance` (1280x720 of the frame before), TLAS → probe radiance | L203, L212, L184/215 | ? | 4.5 for the gather+resolve list; trace list U | Rays miss; our stand-in writes after TemporalResolve. M/C [2][6][7] |
| 14 | **World irradiance cache and light probes** | `CS_IrradianceCache_IntegrateIrradianceSH` 0a5d4f9047b3dce4, `_Shade` a53a7977fe762268 (37 loops), `_ShadeSecondary` be14e72d86362031, `_GatherVBuffer`, `_ShadowTrace`; `CS_Primary_RegisterAllocationRequests` 14264103296aa43a, `CS_Primary_GatherCopy` cfd83392ec9ae408 / ce33eeaaf36bce05 | hits → spherical-harmonic cells, 3D | 40-88 pipelines in our list | ? | 2.3 | Without rays the cache holds sky or noise. `GatherCopy` took 49.7 ms in one command on a 4 GB card. M [8] 1278, C [2] |
| 15 | **Final gather** | `CS_FinalGather_0_1_1_0` 2dc364df5d3278b8, `_1_1_1_0` 940c2635dc1312f4 | probes + G-buffer → diffuse light; 115,200 groups of 32 = one thread a pixel at 2560x1440 | 2 indirect | ? | in the 4.5 | Needs dispatches of more than 65,535 groups: cut on cards not asked → missing tiles. M [5], mandy 2771 |
| 16 | **Reflections** (`sr_tracing`, `sr_denoising`) | tiling `CS_Tiling_Generate_Opaque` 2cc4c197ee29e291, `_Alpha` a14c1da4be7b9837, `_Water` 5e7cd6d3557a6c35; `CS_RayPrePass_*`; `CS_RaytraceVBuffer_*` 6d7fe7745ab9c6d8; `CS_RayMiss`; `CS_ResolveScreenSpace`; `CS_ResolveToMirrorGBuffer`; `CS_SpatialFilter_Std` 63381c3250b287fa; `CS_TemporalResolve2_Opaque_FrameStatistics` 71883e40620a567a | depth, normals, TLAS → half-size HDR | one denoise list of 6 | ? | ≥0.95 | Misses become sky; bounded after. Blue/white glossy interiors. M [5][10], [8] 131 |
| 17 | **Sky and air tables** | `sky_scattering:CS_Transmittance` (256x64), `CS_MultipleScattering`, `CS_SkyView`, `scattering_transmittance_system:CS_SkyAtmosphereLUT` | one 0x220 / 0xC60 constants struct → tables, RGB9E5 or float by a float flag at +0xD0 | once | ? | U | Writes RGB9E5 bits into R32_UINT: needs the alias view. C [3] shader_inputs |
| 18 | **Sky into the lit target, forward draws** | 348e1e8c414c7eca (#2372, 160x90 groups); about 100 forward draws (#2375-3010) | → lit target | 1 + 100 | ? | U | Ran in [8] 827 |
| 19 | **Volumetric fog / scattering** | `CS_Gather_Classified_0..10` (8 = 0184869d6e47e5fa, 1 = bc6ca78d5425c179, 10 = ce30cb330ef34306, 2 = 8bbcbda6), `CS_AccumulateLocalLightInscatteringVolume`, `CS_ResolveVolumetrics` 89ed0b981f99573c, 731a39171b568298 (in-scattering, #2717), apply 577248728544d74b (#3287), `CS_ApplyCombinedDeferred` (960x540 → scene) | depth, lights, probes → 3D volume, half-size fog | 98 pipelines in the list | ? | 3.5 | Rays missing → brown veil; we bound it (`VICTORY_AMBIENT_AIR`). Point samplers matter at silhouettes. M [5], [8] 3590 |
| 20 | **Tiled direct lighting** | `VS_TiledLighting` 25ebc92075b62822, 1d7b30217b395cd8, 72c739b61097456d + `TL_PS_*` by material class, pairs with and without sun | G-buffer, masks, light tiles, gather → lit target + a second R32_UINT light | 192 rectangle draws, 60 per vertex program | G | 5.1 | 128x120-pixel rectangles culled in the vertex program by three tile masks; depth "equal" picks the class. C/M [8] 827, 78 |
| 21 | **Water** | `CS_TransmissionVolumetrics*` 5dc3b25986622949, 6f225b641c5b0708, 926c46bab3b86bd6, 6871d6e4b3ac9a10, a10179ab7eda0dc3; `CS_TemporalResolveWater` 441c0b3940ddfa2d; wave maps 256x256 R32F / R32G32F | wave maps are **read by the CPU** (boats float on them) | per frame | ? + CPU | U | Read back per kind (`VICTORY_TEXTURE_BACK`). Family refused or very slow on 32 lanes until "paired". M [4][5] |
| 22 | **Transparency, glass, particles** | `CS_AlphaTransmissionDepthTileGenerationMip1` 5c6224a6bc3a4066, `...Mip25`, `CS_AlphTransmissionPrefilterMip` 2da4beb386509b77, `CS_TemporalResolveAlpha`; `GpuParticleUpdate:CS_UpdateParticles` 660814153af43185, `CS_DrawBatch` f8f50ab85e7b10bb, `ptfx_CS_lightAtlas_*`; 705 first programs of the transparent passes store tile masks under early depth | lit target, volume from probes → blended | particle updates 11-70 | ? | ≥0.3 | Volume lit by rays → **white specks indoors** without a bound. `VICTORY_EARLY_DEPTH=1` needed at glass edges. M [5][10] |
| 23 | **TAA2 and post** | `TAA2:CS_TAA2_Resolve` df11dcd012cd7382 (Series S: `TAA2U`), `PS_DownSampleBloomFilterKaris`, `PS_UpSampleBloomFilterBlend`, `PS_LuminanceSourceDownsample`, `PS_CalculateExposure`, `CS_BakeACES*`/`postfx_lut` tables, `PS_Composite*` | lit HDR + motion → display | 60 commands in [6] | ? | U | Exposure statistics: 1x1 and 5x1 RGBA32F targets the **CPU maps once a frame**. Auto exposure is part of the frame loop. C [12], [3] |
| 24 | **Upscale, UI, present** | Series X does not use FidelityFX by itself (A [9]), so TAA2 is probably its upscaler (D); Series S: FidelityFX. Scaleform UI (RBF0), Bink movies; `PresentX` with up to two planes | → R8G8B8A8 plane(s) | 1 | G | U (0.23 for the 2D list at boot) | We compose planes. Series X → DLSS needs the title moved onto the FidelityFX path. C [4][9] |

**Contradiction left open.** In [6] (recorded D3D12 order, RX 9070 XT) tiled lighting is list 235 and gather
classified list 276, so fog after lighting. In [8] 827 (GTX 1080, op order) the fog result is applied at
#3287, before the tiled lighting at #3529. Both frames are recording order with lists on several queues;
one program can also appear twice. Order of 18-20 is **U**.

**Counts of one other recorded frame** (dorm, daylight; RX 9070 XT, 33.9 ms; M [6]), for a sense of share, *not*
our card: title compute 10.8 ms (2,947 commands), mesh pipelines 8.7 (8,394), vertex pipelines 3.5 (1,905),
ray-light passes that do not trace 2.6 (969), shadows 2.1 (2,687), post 1.8 (60), final gather and raymarched
lights 1.4, tiled lighting 1.1 (192), culling 0.9, ped mesh 0.5, skinning 0.3; the trace programs 0.12 with no
structure to hit. The costliest single pipelines there are all under 0.75 ms.

### 1.4 Our card's time, by list (RTX 2080 Ti)

Means over ten tables of 256 frames (n2: 22:28:12 to 22:29:44, n3: 22:40:12 to 22:41:41; M, [1]). Title lists:
78.2 ms a frame (75.3 to 87.2; n3's first window is the 87.2), about 257 timed lists. These are the NVIDIA port's
lists, not Vader's, and a mean of ten signature windows, not a run median (section 9).

**What the meter's name means.** A list is named by *how many pipelines it binds* and the *two that sort first*
(compute < mesh < vertex, then by hash): not its heaviest. `VICTORY_CARD_METER_PIPELINES=1` would time every
pipeline, and Vader 0.1.1 has no such meter (C, [10] `cardmeter.rs`). So an identification here means "a list
that contains this program", and the named program may cost little. What is timed is the whole list: its draws, the
port's own commands inside it and every pipeline it binds, not the two named.

| ms a frame | lists a frame | pipelines | first names | What it is | Confidence |
|---:|---:|---:|---|---|---|
| 14.5 | 3.5 | 16-73 | 3b471c12 / 9146291b | meshlet culling, then geometry draws (G-buffer and/or shadow maps) | D: 9146291b = `CS_BatchCullInitArgs` (C, [8] 192); 3b471c12 reads the same heap entry as the five batch-cull programs (M, [8] 825); everything after them in the set is mesh or vertex |
| 6.1 | 1.0 | 69-71 | 00e6aef2 / 03e3e267 | **unnamed** | U |
| 5.1 | 1.0 | 181-182 | vertex 1d7b3021 | tiled direct lighting | C: 1d7b3021 is one of its three vertex programs; 180-command list (M, [8] 827, 78) |
| 4.5 | 1.0 | 4 | 2dc364df / 34fb51b8 | final gather + probe temporal resolve | C ([5][6]) |
| 3.5 | 1.0 | 98 | 0184869d / 037ba4fa | fog: `CS_Gather_Classified_8` and family | C ([7]) |
| 2.4 | 1.0 | 7 | 03c01507 / 44fdeb70 | **unnamed**; 03c01507 is wave64, 4 dispatches elsewhere ([8] 553) | U |
| 2.3 | 0.9 | 40-88 | 0a5d4f90 / 0b922bb7 | irradiance cache / light probes | C ([10] code, [8] 192) |
| 2.2 | 0.9 | 5 | 0a5ecfee / 0ea6fac3 | lamp shadow masks: `_HairOnly` + denoise (the 5cf00dc3 "NoHair" pass may be a third) | C for the two, D for the rest |
| 2.2 | 3.0 | 10-14 | 764ca63d / 87bf9e3f | meshlet culling only, incl. paraboloid shadows | C ([8] 192, 553) |
| 1.7 | 0.8 | 29 | 0072b04d / 128424b3 | **unnamed** | U |
| 1.4 | 1.0 | 15 | 5fae02b7 / 6a62009b | **unnamed** | U |
| 1.3 | 1.0 | 39 | 08055d95 / 0873f80d | writes the 160x90 R10G10B10A2 input the tiled lighting reads (40x23x17 groups) | M ([8] VIcky 2); role U |
| 1.3 | 1.0 | 18 | 04be1ad6 / 11bbed94 | **unnamed** | U |
| 1.2 | 0.7 | 4-5 | mesh 090efc0c + pixel 823fea58 | **unnamed** mesh draws | U |
| 1.0 + 0.9 | 1.0 | 25-59 | 29c54ea8 / 3b471c12, 1a00e721 / 29c54ea8 | culling + geometry, other variants | D |
| 1.0 | 1.0 | 6 | 63381c32 / 6fad2980 | reflections: `sr_denoising:CS_SpatialFilter_Std` | C ([8] 131) |
| 0.6 | 0.5 | 32-34 | 022eb453 / 14dab98c | **unnamed** | U |
| 0.6 | 0.5 | 46-51 | 565cc0b3 / dede4add | G-buffer fix-up, material passes, light-tile buffer | C ([8] 810) |
| 0.3 | 0.3 | 22-23 | 5c6224a6 | glass transmission tiles | C ([5]) |
| 24.0 | about 235 | — | below the 24 largest | not listed by the meter | — |

Sum named or family-named 39.4 ms (50 %), unnamed 14.8 (19 %), not listed 24.0 (31 %). Small rows are lower
bounds: a window where a name is not in the top 24 counts as zero. Besides the title's lists: 3.6 ms a frame of
our lists that bring copies up to date, 0.6 of compare lists (M).

Same passes on other cards, for scale only: the gather list here is 4.5 ms against 0.78 ms on an RX 9070 XT
(0.43 + 0.35, [6]) and 1.2 ms alone for `FinalGather_0_1_1_0` on an RTX 4060 Ti ([5]). The fog program alone
cost 99 ms on an RTX 5070 Ti in a bad window ([8] 3590): **a pass's time on PC depends on memory placement as
much as on the program** (section 3.5).

### 1.5 The G-buffer

Shader side measured over 2,989 "Deferred" pixel programs (M/C, [3] gbuffer.md): 6 colour targets (1,690) or 5
(1,162) or 3 (125). 16,306 of 16,306 exports are compressed half float, so **the signature never tells the
format; only the pipeline does**. Pipelines ship their target formats (C, [12] pipeline-cache).

| Target | Holds | Format (A/C) |
|---|---|---|
| 0 | albedo rgb, a byte in alpha | R8G8B8A8, sRGB view (typeless for the unordered fix-up) |
| 1 | one scalar (red = gloss, A [9]) + 24-bit octahedral world normal over g,b,a (12+12 bits, scale 2047.5) | R8G8B8A8_UNORM |
| 2 | square-root encoded terms (F0; A [9]: `F0 = e*e*(2-e*e)`) | R8G8B8A8_UNORM |
| 3 | two dithered 0-1 values, two byte ids (shading model) | R8G8B8A8_UNORM |
| 4 | motion vectors, screen space, includes the camera (M [5]) | R16G16_FLOAT (RG mask in 2,113) |
| 5 | sixth target of the six-target variants | R8G8B8A8_UNORM |

Consequences: bytes must round-trip exactly (a float16 attachment loses 1 bit on 254 of 256 values and breaks
normals, C [3]). A second pass looks like a G-buffer: 960x960, a probe's (M [5]). Motion vectors are render-size
and unscaled; jitter is in the frame's constants (C [9]).

---

## 2. Queues and synchronisation

### 2.1 What the title uses

| Fact | Mark, source |
|---|---|
| One direct queue (device slot 8) and **four compute queues** (slot 48) in one project; "**five compute queues**" in another, in lists that wait for tags. First queue created is from slot 48 or 8 depending on the source. **In our session the number is U**: no log line names a queue's creation | C/M [12], [3]; U |
| Queue description of the compute queue seen by our tests: `{COMPUTE, 0, pipe 1, queue 0}`: the title picks the hardware pipe and queue | C [4] `queue.rs` tests |
| Our port creates every queue as a bookkeeping object and submits everything on **one DIRECT queue** plus a copy queue of ours | C [4] `queue.rs`, `two_queues.rs` |
| Submissions: 41 `Execute` a frame, up to 88 lists in the main graphics one | M [1], [4] comment (run 30) |
| Lists hold job chains: a compute list of 433 commands with 13 waits; graphics lists shaped "341 dispatches, wait, draws" | M [4] (frame 858, run 33) |
| **A wait is a command in a list** (`wait64(address, >=, value)`), also at positions after work; a **bottom-of-pipe write** (`write64`) writes the tag. Cross-queue order is mostly this, not fences | M [3] console_abi 5.5, [12] submission |
| Boot to story: 12,000 `write32` (ring of 72-byte records), 16,000 `write64` all GPU timestamps **in begin/end pairs**, 4,100 `wait64`, one per frame, met when the list is submitted (the CPU wrote them). From the story load on: job chains between queues | M [3] |
| Only comparison 7 (>=) seen. The wait's flags name the engine held | M [3], C [12] |
| Frames: the title sets 33,333 µs (30 fps) itself (`SetFrameIntervalX`), schedules origin and a type-2 event, main loop waits for the origin; the render thread waits for event 2 of *two presents back* before a present | C [12], mandy vi_patch |
| Frame statistics: asks for the token four frames back; mixes GPU timestamps with its CPU clock | C [12] |
| The title retires transient memory by **frame count**, not by fence | C [12] present |

### 2.2 What breaks when it all runs on one DIRECT queue

| On the console | On one queue | Consequence |
|---|---|---|
| Compute queues overlap the graphics queue | every list adds | Card time of the compute lists is added to the frame. **How much overlaps on the console: U.** Upper bound here: the sum of compute lists' time (not known by queue kind) |
| A wait inside list A can be released by work later in list B of *another* queue | one queue cannot wait inside itself for later work | lists must be **cut at waits** and reordered by hand (`VICTORY_CUT_WAITS`, on). Before it: 2.4-2.9 s from last submission to present (M [4]) |
| Release order = memory order | flight order | a wait released early reads memory still being written: exploded hair, red frames when 445 waits were let go at presents (M [12]). Vader forces a held wait at a present when nothing else runs (C [4]) |
| A list may be submitted again while running | refused by D3D12 | resubmitted lists must be waited for or copied (M [12]) |
| Two queues may write different bytes of one buffer at once | not allowed for one resource in D3D12 | the title's heap is one host copy for us; ordering them is our own rule (C [4] two_queues) |
| A page remap is queue work (C [12]) | `UpdateTileMappings` is queue work too, but only for reserved resources; the title's CPU must see other pages | Vader maps at the call, once flights that may write the pages have landed. **A remap ahead of the queue is documented at the tag** (C, `queue.rs` `copy_page_mappings`, its `shortcut`): a submission held behind a wait that is not met runs *after* the remap, where the console runs it before. So does one still in the line of the submitting thread (`queue/behind.rs`, "map pages: at once"; our runs have `VICTORY_THIN=1` and not `VICTORY_REMAP_SYNC=1`, M [1]). **How often either happens is U** (unknown 8) |

**Async compute as a plan only:** `VICTORY_ASYNC_QUEUE=plan` counts what a second queue would have to wait for; it
does not run it. A list's type is fixed at creation; our translated lists put textures into pixel-shader states
and copy depth twins by draws, which a compute list may not hold (C [4]).

### 2.3 Barriers

Legacy transitions on D3D12; the console's aliasing barriers are "any resource" barriers (C [3]). In the one
recorded frame: 2,507 barrier calls, 943 can be joined to the one before; leaving out all unordered-access
barriers saves at most about 1 ms (M [6]). The title has a list slot for enhanced barriers (C [3]).

---

## 3. Memory

### 3.1 What the title asks for

From our own log, at process start (M, [1] a2, protections as in public `winnt.h`):

| Size | Protection | Range | Reading (D) |
|---:|---|---|---|
| 2 x 24 GB | 0x4 and 0x801 | 0x1_0000_0000 / 0x7_0000_0000 | reservations only: CPU view and GPU-only twin of the same size |
| 1,172 + 563 MB | 0x22004 (coherent, CPU cached, GPU RW) | 0xd0… , 0xdd2c… | CPU and GPU both write ("onion-like") |
| 2,199 MB | 0x2404 (write-combined, GPU RW) | 0xd494… | CPU writes, GPU reads/writes ("garlic-like") |
| 20 + 13 MB | 0x4 | — | CPU only |
| 6,236 MB | 0x2004 reserve | 0xe226… | window over the whole streaming pool (same size) |
| **2,505 MB** | 0x2404 reserve | 0xfada… | write-combined reservation made 8 s later; what is mapped in it: U |
| 185 MB | 0x1 | 0x3ed7… | the 32-bit graphics heap |

Physical pages held, cumulative: **710 MB**, then +185 MB (the 32-bit heap), then +6,236 MB (99,776 pages, the
streaming pool) = 7,131 MB (M, [1]; the same 99,776 in C [12]). `alias_rt.rs` states the 710 MB pool is the
Series X render-graph pool with 64 KiB aliasing (C [4]).

The 32-bit heap is five pieces with five protections (M, [5], found by logging calls): 10 MB 0x1004 (GPU read-only),
1 MB 0x1404, 27 MB 0x8404 (execute-read: command and argument memory), 47 MB 0x2404, 100 MB 0x2004. Shaders' writes
declared over the GPU-read-only 38 MB can therefore be nothing (D). **Vader already leaves those parts out**
(`VICTORY_GPU_RO_SKIP`, on unless `0`, C [4]; none of a1, a2, b1, b4 sets it, M [1]): 393-425 MB a frame clipped in their
protocol medians (340-460 over single lines). So the measured gains below are in our frame already and are **not**
gains to take:

- RTX 3080, DLSS Performance (1280x720 inside, CPU-bound): 206 MB a frame clipped, +16.1 % median fps; the same card at
  native 1440p (card-bound, more like our runs): +5.8 % (M, [4] `findings.md`).
- RTX 4060 Ti: 1,340 MB a frame less declared, -0.76 +-0.72 ms (M [5]).

What is left to gain from it: U, and nothing by that switch. What it mainly saved on the 3080, the submitting thread's
wait for flights (35.7 to 20.5 ms at native), is 0.1 ms here in the median (M [1], 3.6-16.9 at worst); steps planned on the card still
take 7.3-7.9 ms.

By class in this title: about 1.3 GB coherent, 3 GB write-combined, 4 GB non-coherent (cached, GPU-writable), 16 GB
pool with a GPU twin (A [10]). Title in total about 11 GB committed: heaps 5 GB + pool 6 GB (M [10] Neo). The public
console figure for the whole machine: 16 GB, 10 GB at 560 GB/s, 6 GB at 336 GB/s (A/official, section 7).

### 3.2 Who writes what

Marks: ocean C [4]; exposure C [12]; sizes C [2]; small copies A [10]; skinning C [4]; the rest D from the protections
and from which copies move. The table is not complete (unknown 3).

| Range | CPU writes | GPU writes | CPU reads GPU results |
|---|---|---|---|
| Constant/upload memory (`AllocateUploadMemory`) | yes, every frame | the 27 MB + ring never | no |
| 47+100 MB of the 32-bit heap | yes | skinning outputs, through one view that also spans the 27 MB read-only part (174 MB) | U, small pieces known (below) |
| Descriptor heaps | as plain 32-byte records | none known | no |
| Streaming pool | via DirectStorage into **physical page lists**, and CPU | `CopyPageMappings` only moves pages | texture data no |
| Ocean height/displacement 256x256 R32F, R32G32F | no | compute | **yes, physics** |
| Exposure statistics 1x1, 5x1 RGBA32F | no | yes | **yes, once a frame** |
| Structure sizes (compacted) | no | builder | **yes, one or two frames later, without checking** |
| Copies of 64-256 bytes in write-combined memory | — | yes | **yes** (overexposed if not copied back below 256 B: A [10]) |

In a Wine count of another tree the title's code touches 2.5-5.5 % of the pages shaders write each frame
(M, [10] audit 3.3, one scene); about 96 % of stores were overwritten before any CPU read on another title. We have
**not** counted this for our tree: unknown 3 in section 6.

### 3.3 Streaming, paging, textures

| Fact | Mark, source |
|---|---|
| 17 DirectStorage queues seen, all capacity 4,159, priority value 2, file source, one name; 32 MiB staging asked once; completion by polling a status array; signal/event enqueues not used | M [1], C [12] |
| Destinations are **64 KiB physical page lists** with a byte offset (option bit), reads held back until the title's own `Submit` (page table filled late) | C [3][12] |
| Decompression: zlib and BCPack (BC1/3/4/5/6H/7), sometimes both; textures ship in console block layout, 357,115 descriptors, 4 KiB `SW_4KB_S` for most, 64 KiB `SW_64KB_D` for 39,283 | M [3] textures |
| Streaming state per texture: small levels first; large levels either unmapped or replaced by the **next texture packed where they would be** | C [4] tiles.rs |
| Page moves while standing indoors: about 350-390 views noted a second (3,520-3,900 per 10 s); 45,800-46,500 such views alive | M [1] |
| While streaming in the idle camera: 850-1,600 pages of 64 KiB mapped a second; 90-270 ms of a frame on the mapping thread in one port | M [5] |
| Sampler feedback: no census of the shaders for feedback writes was found; `TILED_RESOURCES` flag in 30 shaders. Whether the title streams by feedback or by its own CPU logic (it holds only some levels) is **U**, leaning CPU (D: `CopyPageMappings` are CPU-driven) | C [3], D |
| Console hardware SFS, hardware BCPack, 2.4 GB/s raw, 4.8 GB/s compressed | official, section 7 |

### 3.4 Textures, targets, formats on the card

- Placed, 1 pool of 710 MB on the console; on our card each transient gets its own allocation, 1.5-3.1 GB, unless
  `VICTORY_ALIAS_TARGETS=1` (C/A [4] `alias_rt.rs`).
- Depth as unordered access: 57 of 57 such textures in our runs get a colour twin; 13 copies a frame each way (M [1]).
- R9G9B9E5 over R32_UINT (section 1.2): copied through a buffer before; `castable formats` removes it (M [5]).
- Formats placed over each other (aliases of address): 1,682 slots "moved, same bytes", 14,956 with other bytes shown
  neutral by our rule in one run (M [1]).

### 3.5 What the PC must do instead, with our numbers

| Need | Our number (a1/a2 medians) | Cost |
|---|---|---|
| Notice the title's CPU writes | 211-237 thousand window asks a frame, 60 % answered from card memory; 470-490 changed heap pages; 383-406 thousand slots looked at, 22-25 thousand mirrored or left to draws | about 9 ms a frame for the records, 4.9 ms asking the write watch (M, one a2 second) |
| Send what changed | 54-57 MB of copies a frame, 30.5 MB in 596 runs of a submission's own bytes, 35 MB of texture detiles/uploads | 35-38 ms "preparing" a frame (M, run medians) |
| Find and land what shaders wrote | 7,800 (or 5,800) pieces of 64 KiB compared, 12 MB fetched, 5 MB landed (1,326 pages), 1.2 MB in 32-byte blocks, 0.9 MB as dwords | relay thread 25 ms landing beside the submitting thread, 4.6 ms of waits (M) |
| Leave on the card | 25.4 GB "declared written" in write-combined memory a frame, left (`VICTORY_WC_NO_BACK`) | — (M) |
| Copies in card memory | 3,576 copies, 2.1 GB; title buffers 3,421 copies, 915 MB; windows 150 of 916 MB | (M) |
| **Window copies in the PC's memory** (the log calls them "read over the bus") | 633-644 copies (two lines of a2), **3.9 GB** long in all. Of that, copies 3.4-3.9 GB long (3,376-3,914 MB over the protocol lines of a1, a2, b1, b4; medians 3,444-3,698) were asked for **at least once in the last four frames**: lengths of whole copies, over four frames (C, `shadow.rs` `places`). Neither a frame's reach nor bytes read | **no PCIe traffic is measured**. Another meter: hottest windows on the card would serve 82 % of the asks against 60 % (M) |
| Textures | 3.8 GB of card texture copies; 4,253-4,370 MB uploaded since start; 16,600 slots waiting, 92.3 % budget line | room ("no room, new textures wait", M) |
| Totals | process 22.5 GB in memory, 27.5 GB private; card 9.7-9.9 of 11 GB; shared with the card 8.0-8.5 of 15.6 GB | (M, [1]) |

Cost of reading memory across the bus, elsewhere: a 256 MiB buffer random read 222 ms in system memory against
8 ms in card memory (RTX 4090, M [12]); random reads
inside 1 MiB: 131 ms in imported memory, 1.1 in a driver heap, 0.8 in card memory). Over the card's budget by 1 GB, one compute pass took 28 times as long
(M [6]). In the one run with all windows in card memory (RTX 4060 Ti, 892 MB of them over the bus before) the frame went
from 57.0 to 66.2 ms, at 10,300 and 11,100 draws, since their bytes are then sent up (M [5]): whether our 3.9 GB of
window copies cost the card time is **not** shown (unknown 6).

---

## 4. Shaders

### 4.1 Counts

26,503 containers / 26,698 programs in the 1.0.2.1 package (M [3] shader_library, design.md):

| Stage | Containers | wave64 (by header) | Note |
|---|---:|---:|---|
| Pixel | 12,101 | 10,974 | 1,127 wave32 |
| Mesh | 9,282 | 9,282 (all) | 128x1x1 threads, 128 vertices / 128 primitives declared |
| Compute | 2,689 | 1,154 | 1,535 wave32; 1,558 of 2,703 have ≤32 threads |
| Vertex | 2,236 | 2,236 (all) | 195 also built as export stage for geometry |
| Geometry | 195 | 195 | all `GS_VoxelizeGeneric` |
| Amplification, hull, domain | **0** | | no VRS, wave-matrix or stream-output shader (C [3] feature scan) |

The shipped pipeline cache holds 25,471 graphics and 2,693 compute pipelines: 13,383 vertex+pixel, **10,726
mesh+pixel**, 1,336 mesh only. Their 21,522 native programs are builds of 6,522 shaders with pipeline state (M [3]).
Our device slots: 25,450 graphics and 2,689 compute "pipelines asked for through a method we do not write", at load
(M [1]): the title asks for its whole cache and is refused. That it then
makes the pipelines it needs from the containers is D (the pipelines we do make come from containers).

Other counts: ray node-test in 64 compute programs, 716 sites (M [3]); raw-address access in the 64 traversals and
the builder; 685 shaders use 64-bit image atomics; 10 pixel shaders use pixel-ordered access; 30 tiled-resource
flags (C [3]).

### 4.2 wave64 dependence

23,841 wave64 programs; what makes one *depend* on 64 lanes: LDS shared by the 64 of a group; `v_mbcnt`, ballot or
bit count used as data; `v_readlane` of a fixed lane (`readlane 32`, `lane 63`); reads of a first lane after EXEC
has changed; `SV_GroupID` spacing (NVIDIA's 2D groups are not filled in row order) (C, [4][5][12]).

Result on 32-lane cards (M, [5], 2,682 compute programs): 2,449 as they are; 84+28+27 exact without early-outs/skips;
30 in the "allocation idiom"; 7 paired; 1 wave-wide (`CS_Visibility` 369cbe906ea72764); 34 approximate; 22 refused: the
nine counts are the 2,682 of that run's 2,734 containers that carry an entry point's name. Vader folds one 64-lane wave into one 32-lane host
wave (175 programs, C [4]). Cost of the exact barrier forms is
large (3 ms against 0.03 ms for one program, M [5]): use the folded/paired form.

Mesh programs have 128 threads in one dimension = two waves of 64 with `GS_ALLOC_REQ` per group; on 32-lane cards ports split or fold them
("4x groups" in one), and every program declares `SetMeshOutputCounts(128,128)` (C [7][12]).

### 4.3 Draw model

Indirect executions: every one has at most one record and no count buffer (M [5], 13,000 a frame there). Five command signatures, one argument each (DRAW,
DRAW_INDEXED, DISPATCH, X dispatch type 0x69, DISPATCH_MESH) (C [12]). Between two executions of one pipeline (6,500 such pairs of
13,000 executions) the title sets 1.7 tables, 0.9 root views and 0.9 constants on average (M [5]). Merging consecutive
records into one `ExecuteIndirect` would save nothing (4,483 of 6,727 change their binding, M [1]).

### 4.4 Descriptors and addresses

| Fact | Mark, source |
|---|---|
| Root signature: each root parameter has one SGPR (table, constant) or two (root descriptor). Graphics at s8, compute at s4. Only eight distinct user-data layouts over 25,471 pipelines' chunks | C [12], [3] |
| The user-data table offsets are in dwords; T# 8 dwords, V# 4, sampler 4; CPU address = GPU address | C [3][12] |
| View heap: title uses slots below **606,782**; 170,000 of our 1,000,000 host slots free at the worst | M [1] |
| Textures and buffers are mostly **picked by index inside the shader**; nothing on the CPU says which are read (`feedback.rs`). 104,198 to 106,374 textures picked by index uploaded at that point of a2 | C [4], M [1] |
| Samplers: literal S# words in shaders (up to 25 static), heap samplers without border tables | C [12] |
| Meshlet buffers, instance arrays: structured buffers addressed by index; skinned/rigid geometry read through raw views | C [3] |
| Data read by raw 40-bit address: builder and traversal only (59 of 64 translate) | C [2] |

---

## 5. CPU side

| Fact | Mark, source |
|---|---|
| The console: 8 Zen 2 cores, 3.8 GHz, 3.6 GHz with SMT; 7 cores / 14 threads for games is another project's figure | official (section 7); A [13] |
| 56 title threads in one boot sample (still loading, RTX 5090 host), 97.6 % blocked | M [8] 64 |
| Frame driver: main loop waits for the frame origin, then makes work; a **render thread** records and presents, and waits for the flip of the frame two back. Lists are recorded on several title threads (about 59,000 calls a frame; on the console written inline into the list's own buffer, C [3][4]) | C [12]; M [1]; threads D |
| The frame's hand-off: the title retires memory by frame number, not by fence; frame statistics are read four frames back | C [12] |
| On a 9950X3D the title's main thread is **22 ms a frame of its own work**, the longest part; main + render thread form the longest chain in 4 of 5 frames | M [4] speed-methods, neo-changes 4 |
| Memory ordering the CPU relies on: waits for `>=` values in memory written by the GPU | M [3] |
| Where the title waits for the GPU: the flip event before a present, fences (a frame-end spin of under 1 % of running samples in [12]), value waits **on the queues**, not the CPU. It does *not* wait for structure sizes: it reads them later "without looking whether it is there" | C [12][2] |
| What is CPU-bound on the console: **U**. Public Microsoft figure: storage should take 5-10 % of a core; title's own timers unknown | U |
| Physics reads ocean textures the GPU writes; in one count (another tree, one scene) title code touched 2.5-5.5 % of the pages shaders write | C [4], M [10] |
| The layer on our PC: list calls 304-328 ms a frame over all list threads, one submitting thread 54-60 ms. Process 8.7 of 12 threads on the PC of [5]; 278 write faults a frame on title threads in one machine | M [1][5] |
| The 30 fps cap is the title's own; whether the simulation steps by measured time is only inferred in [12] | C [12][4]; U |

---

## 6. What is not known

Ranked by what it decides. Cost: "switch" = an existing variable; "dump" = a run of ours; "counter" = code to add.

| # | Unknown | Why it decides | Cheapest way |
|---|---|---|---|
| 1 | **Which pass is each of our lists / 60,000 calls**, with time | decides what to port first | `VICTORY_RECORD` one indoor frame on our card (diag build, 1 run), then `victory replay <folder> --awake --loops 9 --timing detailed` (hashes and ms for every command; the `--names` option is ReVIctory's, Vader's replay has none). Also port `cardmeter.rs` with `VICTORY_CARD_METER_PIPELINES` (a day) |
| 2 | **What really runs asynchronously on the console**, how many queues (4 or 5) | renderer shape; potential frame gain | counter: log each queue's description at creation and its kind at each `Execute` (a few lines), then card time by queue kind in the meter: the compute sum is the upper bound of the overlap. The overlap itself cannot be seen on a PC |
| 3 | What the CPU reads of GPU results, per page | defines what must come back, when | `VICTORY_READ_WATCH` exists only as a name in a `texback.rs` comment: write it (sample landed blocks to no-access, count first touches by code address; 1-2 days, design in [10] audit U0), then one indoor minute |
| 4 | Pass order on the console, and whether fog precedes tiled lighting | frame graph | dump one frame's op list (`VICTORY_CAPTURE` + `VICTORY_DUMP_TARGETS`) with the wait/write values printed per list; build the dependency graph; the title's own `write64` timestamp pairs give its own pass names only if we also print the surrounding dispatch |
| 5 | What the ray structures need to be right (compaction, missing pages, parity of the instance ring) | indoor light | `VICTORY_BVH_TRACE=1` on one run with the builder (`VICTORY_BVH_WATCH` of the study is not in the tag); offline mirror test of rt-cores-study |
| 6 | What the card reads over the bus from the window copies | 3.4-3.9 GB of copies (by length) were asked for at least once in four frames; no measure of bytes read or of PCIe traffic | `VICTORY_WINDOW_HEAT=1` against off at one save (a switch, no code); then Nsight's PCIe-read counter on one frame |
| 7 | Which lists/passes use which `write/wait` chains | sync design for a second queue | `VICTORY_ASYNC_QUEUE=plan` run, plus printing address, tag, queue for the 27 waits of one frame |
| 8 | **How often** a `CopyPageMappings` runs ahead of work sent before it (that it can is documented, section 2.2) | texture correctness | counter: at each move, the submissions held behind a wait or in the line; each move's next read that names the page |
| 9 | What drives streaming: own logic or sampler feedback? What is asked per second? | memory budget | DirectStorage byte counter per queue (bytes and destination page count per second) |
| 10 | Frame-pacing rule and how long the title tolerates late GPU results | whether a renderer may finish work a frame later | `VICTORY_TIMELINE` for 3 frames at 30 fps with present times; test of slow completion of fences (a switch) |
| 11 | Descriptor heap traffic: which 12,000 slots a frame must be mirrored | preparing time | the store hook of mandy's `LEONIDA_PORT_DESCRIPTORS` (writers noted at the store) ported and counted |
| 12 | What wave64 programs really read (float modes, denormals, rounding) | translator correctness | compare outputs of programs in a captured frame with a reference translator on the same inputs (replay) |
| 13 | Meaning of unnamed programs (00e6aef2, 03c01507, 0072b04d, 5fae02b7, 04be1ad6, 022eb453) | 15 ms of 78 | the containers carry the entry point's name (our drop lines print it): list hash and name over the machine's shader archive or cache once, offline, no game run |
| 14 | G-buffer formats per pipeline (section 1.5 is inferred) | our own targets | offline: `fivestar shader psocache --out` prints each pipeline's RTV/DSV formats from the package; one run's `OMSetRenderTargets` log confirms |
| 15 | Console cost per pass | nothing else measures it | none public; only an owner of a devkit's PIX capture, not available. Do not assume |

---

## 7. What Microsoft publishes about the console, and what stays under NDA

Only pages readable without an account. Site: `docs.xbox.com` (`devdocs.xbox.com` forwards to
it; its `llms.txt` index works without sign-in). `learn.microsoft.com/gaming/gdk` still answers and marks its
console graphics sections "Authorization required". Read 2026-12-01.

**Public (official):**

| Topic | What it says, in one line | Link |
|---|---|---|
| Opening of docs and GDK (2026-03-11) | "no NDA required to read, install, or start building"; `winget install Microsoft.GDK` | https://developer.microsoft.com/en-us/games/articles/2026/03/gdc-2026-press-start-get-your-pc-game-ready-for-xbox-in-one-day/ |
| What remains NDA | `docs.xbox.com/nda/nda-topic-directory.md` lists every NDA page by name | https://docs.xbox.com/nda/nda-topic-directory.md |
| DirectStorage on console (full page) | 50,000 requests/s at 5-10 % of a core; hardware BCPack + DEFLATE + swizzle; status arrays, events, fences; 64 KiB page destinations; ≥2.0 GB/s over 250 ms; priorities 1:10:100; order only for notifications | https://docs.xbox.com/build/console-features/storage/directstorage/directstorage-overview.md |
| XMem working page | physical pages are 64 KiB; many maps of one page allowed, not with different cache attributes; 2 MiB maps from 32 pages | https://docs.xbox.com/build/console-features/memory/system-memory-working.md |
| Cross-core costs | shared writable lines are the expensive case | https://docs.xbox.com/build/console-features/memory/Cross-Core-Memory-Costs.md |
| Sampler feedback: why | two uses: tiled streaming, texture shading | https://docs.xbox.com/build/core-features/graphics/newfeatures/sfs/why-sf.md |
| Mesh shaders overview/meshlets | public intro of the pipeline; Microsoft's own sample code MIT | https://docs.xbox.com/build/core-features/graphics/newfeatures/ms/ms-overview.md |
| **Raytracing index card** | XDXR uses LBVH + treelet restructuring; "does **not currently support the RayQuery object described in DXR 1.1**" (so the title's compute traversal is the console's normal way); standalone traverse exists | https://docs.xbox.com/build/core-features/graphics/newfeatures/raytracing/index.md (the linked pages are NDA) |
| D3D12 API reference | feature level, mesh tier, `WAVE_MMA_TIER`, structures of ray tracing, `D3D12_MIP_REGION` etc., also eight public `d3d12_xs` pages | https://docs.xbox.com/_llms/en/apis/gdk-apis/graphics-api-reference.txt |
| Frame pacing sample (MIT) | `SetFrameIntervalX`, `ScheduleFrameEventX`, `WaitFrameEventX`, `PresentX` with token and `ImmediateThresholdPercent`, `GetFrameStatisticsX` | https://github.com/microsoft/Xbox-GDK-Samples/tree/main/Samples/Graphics/FramePacing |
| Other samples | MeshletCull, VisibilityBuffer, ExecuteIndirect, SimpleSamplerFeedback, DirectStorageTextureShuffling, XBTC, SimpleDirectStorageCombo | https://github.com/microsoft/Xbox-GDK-Samples (MIT, pushed 2026-11-11), older: https://github.com/microsoft/Xbox-ATG-Samples |
| DirectX specifications | enhanced barriers, sampler feedback, mesh, DXR, ResourceHeaps, tiled resources | https://github.com/microsoft/DirectX-Specs |
| Machine | 8 Zen 2 cores 3.8 / 3.6 GHz SMT; 52 CUs at 1.825 GHz, 12 TFLOPS RDNA 2; 16 GB: 10 at 560, 6 at 336 GB/s; 2.4 GB/s raw, 4.8 compressed | https://news.xbox.com/en-us/2020/03/16/xbox-series-x-tech/ |
| SFS, velocity architecture | feature description, no limits | https://news.xbox.com/en-us/2020/07/14/a-closer-look-at-xbox-velocity-architecture/ |
| Hot Chips 2020 slides | GPU block diagram | https://hc32.hotchips.org/assets/program/conference/day1/HotChips2020_GPU_Microsoft_Jeff_Andrews_v2.pdf (slides not readable on this machine: not read) |
| AMD RDNA 2 ISA, machine-readable ISA | public; cited by the ports, not re-read here | https://gpuopen.com/machine-readable-isa |

**Under NDA (names from the public directory only; nothing behind them was read):** Direct3D 12 differences PC vs
Game OS; Direct3D 12.x overview; colour and depth compression; hardware overlays and swap resources; graphics
memory overview (and with it heap and page rules); D3D12 enhanced barriers on console; GPU overview; GPU
synchronisation; texture layouts and tiling; serialized/derived PSOs; ray tracing (builders, compression, hardware,
offline RTPSO, k-DOP, standalone traverse, best practices); all VRS, sampler-feedback API, XBTC, mesh usage; HDR;
frame-pacing presentation; CPU white papers; PIX, all presentations; `xg_xs`, `d3d12_xs`, `dxcapi`,
`d3dx12_xs` members; memory tools. Microsoft's blog says the platform architecture is "all there"; for the
console's GPU and memory that is not what the site shows.

---

## 8. Sources

| Id | What | Pin |
|---|---|---|
| [1] | Our runs: `vm-tools/game/RESULTS.md`, `logs/a1 a2 b1 b4` (Vader 0.1.1), `n2 n3` (NVIDIA release, timing meter), RTX 2080 Ti, 2026-11-30 | this machine |
| [2] | `docs/fork-ray-tracing.md` | vader-0.1.1 |
| [3] | ProjectLeonida/mandy `docs/*` (gbuffer, shader_library, shader_inputs, pso_cache, strand_grooms, textures, d3d12_xs_console_abi 5.5, directstorage, isa_coverage, design, d3d12_vulkan) | 2878a3911, 2026-11-30 |
| [4] | Vader code and docs at the tag: `queue.rs`, `host/two_queues.rs`, `list.rs`, `frame.rs`, `indirect.rs`, `tiles.rs`, `texback.rs`, `feedback.rs`, `alias_rt.rs`, `memory.rs`, `docs/findings.md`, `wave64-folded.md`, `speed-methods.md`, `neo-changes.md` | 11e6e25c4 |
| [5] | mandy `d3d12/docs/findings.md`, `d3d12/scripts/play-nvidia.ps1` (RTX 4060 Ti, RX 6800) | 2878a3911 |
| [6] | ReTerryDavis/ReVIctory `docs/card-time.md` (RX 9070 XT replay; only its timings are used, see below) | 925ac0a3, 2026-11-30 |
| [7] | Yaekai/victory-scarlett-3070 `tools/docs/heavy-passes.md` (names by program; card not stated) | ae29c7b4 |
| [8] | Issues: Marvisak/VIctory 841, 653, 3590; JMAN730/project-flamingo 591, 810, 825, 827; fxceless/victory-fork 10, 1025, 1278; pragyaangaur/VIctory-macOS 50, 131, 442, 553; neonbyte1/VIctory 192; Xeltax/VIcky 2; kylepelham/El1xr 78; BareMetalVI 1; ThatRecompDev/five-star-recomp 64; trustno1-coder/VIctory-NVIDIA 1370; KyleS98/VIctory-Neo 3; mandy 2771; Dathinel/victory-4gb 4; PastiiJay/klbf-lab 74 | read 2026-12-01 |
| [9] | Kemerd/Broadside-RT `docs/dlss.md`, `hdr.md`, `fork-ray-tracing.md` | 3c6961eb |
| [10] | VIctory-NVIDIA `cardmeter.rs`, `unified-memory-audit.md`, `unified-memory-classes.md`, VIctory-Neo `docs/memory.md`, `neo-changes.md` | v2026.11.30.03; Neo 6eaa2f30 |
| [11] | mandy `gbuffer.md` (in [3]) | |
| [12] | ThatRecompDev/five-star-recomp docs: `pipeline-cache`, `rendering`, `raytracing`, `d3d12x-submission`, `-indirect`, `-present`, `gpu-resources`, `physical-memory`, `directstorage`, `shader-waves`, `cpu` (executable read only to understand; its addresses are not repeated here) | da50c0b8 |
| [13] | kelvaroq `documentation.md` | 6fdf85a |
| [14] | `work/vader-rt-study` `docs/rt-cores-study.md` and the issues it cites | 21ff41580 |

**Not used, and why.** ReVIctory `docs/xbox-api-notes.md` and `title-*` (its author audits against restricted
console headers: opened by mistake for its first half, closed, nothing of it is in this document); ReVIctory
`streaming-paths.md`, `shader-status.md`, `title-*` (same tree: not opened); mandy `bvh.md`'s header field table and the
five-star BVH header table (they follow a console header published in a game engine: only the archive counts were
read); mandy findings' BC7 check against a local restricted tool; ToLIManl/VIctory-Hydra (a commit names the
restricted ABI: not opened); xcl's console-compiler measurements (not needed); any page
that asked for an account. The pages of section 7 marked NDA were listed by name from Microsoft's public
directory, not read. The `class` meanings in [10]'s memory-class table quote a page of that NDA list; only its
sizes are used here.

---

## 9. What contradicts, and what to use

"HVW" is [how-vader-works.md](how-vader-works.md).

| Question | Says | Use |
|---|---|---|
| Card time of the title's lists (NVIDIA port, indoors) | here 78.2 ms; HVW 75.9 (n2) and 78.6 ms (n3), and 60-64 ms | All right, of different windows: the mean of the ten signature windows of n2 and n3; run medians of the per-kind line, which also holds the present copies; single lines after the protocol. For a run, HVW's medians; for shares by list, section 1.4. None is Vader's: its split is U |
| "Preparing" a frame | here 35-38 ms; HVW 47-53 and 54-60 ms | Three scopes of one thread, overlapping: the frame line's preparing, its submissions, all it worked. Never added, and not CPU-active time. HVW's table |
| Landing of shader writes | here 25 ms (one a2 second); HVW 22.5-24.3 ms | HVW's protocol medians |
| Window copies over the bus | here "the card reads PCIe", 3.5 GB a frame (older text); HVW "not measured bus traffic" | HVW. Lengths of copies asked for over four frames (section 3.5) |
| Clipping of declared writes | +16 % (older text), +5.8 %, -0.76 ms | All on other cards, and the switch is on in our runs (section 3.1): nothing to add |
| Remaps ahead of the queue | early or late "deduced" (older text); documented at the tag | Documented; only the frequency is U (section 2.2) |
| Number of compute queues | four [12], five [3] | U in our session; both are readings of other ports |
| Fog before or after tiled lighting | [6] after, [8] 827 before | U, section 1.3 |
