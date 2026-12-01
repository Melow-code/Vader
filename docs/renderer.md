# Our renderer (`crates/vader-gpu`)

Selected with `VADER_RENDERER=1`. Unset, the old runtime (`victory-gpu`) is used and nothing changes.
Status on 2026-12-01, branch `work/vader-renderer` from `vader-0.1.1`: **the host draws by design and has
not drawn yet.** One build has run on Windows (527c98502: device and queues made, then two refusals stopped
the title; both are answered since). Everything after it is checked on Linux only (tests of the plain-data
parts, clippy for `x86_64-pc-windows-msvc`). The first milestone below is not reached yet.

## The rules

1. **Memory by what the title says.** Page protections say which processor may write; a resource's
   creation flags say what the card does with it. Every byte has one owner:
   - *CPU writes, card reads*: title memory owns it. The card gets a copy at release points (a
     submission that names it): all of it the first time, then only pages the kernel's write watch
     reported.
   - *Card only* (targets, depth, what shaders write): card memory owns it. Title memory holds an
     address for it and no bytes.
   - *Both* (buffers shaders may write): an owner per page. The title places one over its whole 32-bit heap
     (174 MB, of which 27 MB are read-only for the card). Title memory owns a page until a card write to it is
     recorded; card writes to buffers are refused by name so far. A protection refuses a write to a page, never
     a resource. `Map` of a card-owned texture says so.
   No mirror is kept. Nothing is compared. A range the kernel does not watch is copied whole and
   counted (`unproven` in the log line of each present): that number decides when a better proof is
   needed.
2. **One frame graph.** A list call becomes one typed command when it is called. A closed list is one
   recording. A submission replays each recording once. No second recorded form.
3. **Lifetimes by fences.** A recording holds what it names. The host keeps every step of a submission
   until its fence is reached. A signal or a bottom-of-pipe write happens behind the work ahead of it,
   never before.
4. **`unsafe` in named modules only**: `abi::object`, `abi::read`, `abi::layout`, `memory::title`,
   `host::raw`, `host::d3d` (with its parts `pipeline`, `heap`, `memory`, `draw`, `compose`). The crate
   denies `unsafe_code` everywhere else.
5. **Files below 600 lines; every mechanism names the title behaviour that forces it** (the first lines
   of each module).

A call that is not served fails once, loudly, with its name and the shape of its arguments
(`UNSUPPORTED by vader-gpu` in the log), and is counted after that. A draw recorded behind such a call
is dropped, not drawn from incomplete state; a refused dispatch takes only the draws that read what it was to
write. Every refusal's first line has the slot, the offset and the title code that called; every *reason* a draw
is refused for is said once and counted (`census::reasons`). Every 2^n-th and every 600th present logs the
census: each
call the title made, by name, with how many were served and how many refused.

## What the first screens ask

From `logs/t011-a.log` (the old runtime on the reference PC) and its code. M measured (a line of the log), C read
in code, D deduced.

| What | Mark |
|---|---|
| 1 draw a frame in frames 3 to 354, 11 from 355, about 4 during the logo movie (frames 1335 to 2240), 8 to 10 after; no mesh pipeline before frame 3216 | M |
| 1 dispatch a frame from frame 157 on (M); of program 052a2316a03b9ba1, the only compute program bound then (D); two more programs at frame 1341 (M) | M, D |
| 2 lists and 3 submissions a frame, 33 list calls with one draw; one wait for a memory value (`>=`, 64 bits), met at submission | M |
| Programs drawn: 58d92608/edc1cad8 (frame 3), 571fe570/02c6cf86 and d166c341/e370f602 (355), f7f331c8/3bfe730f and 80cb958c/f9bf13c6 (the movie), bbc8a9d9/82ba5eae and 5b78f462/013b7132 (2241), a59924ec/a820d0c3 (2720), ea212fca/1579833b and 67e814f3/46447d58 (3045) | M |
| These read 0 to 2 user dwords a stage; only the movie's have an immediate sampler | M |
| Every one is made through the stream form (the old runtime draws nothing with the other forms, and it drew all of them) | D |
| Two planes are presented from frame 1 on, R8G8B8A8, 2560x1440, the interface over the scene | M |
| A plane is made sRGB and drawn as UNORM (texture 29, view 28) | M |
| The movie is three planes filled by the CPU, linear rows, one byte a texel (3840x2160, two of 1920x1080): 12.7 MB a frame | M (sizes), D (R8) |
| 924 slots hold views of placed memory by frame 300, 6,459 views of objects; 462 textures, 96 MB | M |
| Copies of buffers: none in most seconds, 6 to 8 a frame in two of them; no texture copy, no read-back | M |
| Two-dimensional interface: tables of a texture and a sampler, constants in tables or root views, no depth | D |
| Which of them index the whole heap, the vertex formats, the topologies | unknown: the first-bind lines say |

## Interface table

"Old" is what `victory-gpu` serves at the tag: the upper bound of what the title needs.

| Object | Old serves | Ours | Not served yet (refused by name) |
|---|---:|---:|---|
| Device | 46 | 46 | the console's pipeline library (2 calls, null pipelines as the old runtime gives); write views of placed textures |
| Queue | 12 | 11 | `CopyPageMappingsBatchX` (streaming); `Wait` for a value only later work sets |
| List, recorded | 61 | 53 | mesh dispatch (2), `ExecuteIndirect`, copies of textures (4), resolve |
| List, executed by the host | | draws, dispatches, clears, copies of memory | see below |
| Fence | 5 | 5 | |
| Resource, heap | 6 | 6 | aliased targets and CPU-filled resources exist and are refused at use |
| Descriptor heap | 3 | 3 | |
| Allocator | 2 | 2 | |
| DXGI (device, adapter, factory, output) | 7 | 7 | |
| `d3d12_xs.dll` exports | 6 | 6 | |

Accepted with a stated reason and nothing recorded: barriers (the host derives states from use,
`graph::barrier`), root signatures on lists, pipeline syncs (one queue in order), depth order, shading rate,
discards, query marks (query results are the old runtime's fixed answers).

## How a draw becomes the host's

1. `graph::replay` folds the title's state into one `Draw`.
2. `pipeline::state` and `pipeline::layout` give the fixed state and the root signature as plain data;
   `host::pipeline` makes the pipeline once for each topology type it is drawn with and says the result once. The
   translation is not cached on disk: some twenty programs are drawn before the world loads.
3. `pipeline::tables` says which descriptors of each table a program reads; `host::bind` copies them into a
   bounded heap (64 blocks of 1,024 views, 16 of 128 samplers; `blocks`), once a submission and content, and the
   user data gets the copy's offset. A program that indexes the whole heap, or a table by a value it computes, is
   refused by name: the draw does not say what it reads.
4. `resource::upload` detiles what the title fills, at a release point and only when the write watch says so;
   memory the kernel does not watch is copied whole each time and counted (`unproven_mb`).
5. `graph::geometry` copies the vertices and indices the draw reads, and gives the console's topologies indices.
6. `host::present` copies one plane or composes two.

## What the first run should answer, and where

| Question | Line |
|---|---|
| Does each pipeline translate and get made; its inputs, targets, tables, root views | `vader-gpu pipeline, first bind: made` / `REFUSED` |
| What the first twelve frames do, then every new shape of step | `vader-gpu step:` (at most 600) |
| Why work is dropped, every reason with its count | `REFUSED by vader-gpu`, then `refusals and notes since the start` at each census |
| What is drawn, dropped, uploaded, and the CPU time of it | `vader-gpu host (totals since the start` at frames 2^n and every 600 |
| The device's state | `removed=` in the same line; 0x0 is healthy |
| Bytes copied with no proof of change | `unproven_mb` in `vader-gpu: presented` |

## Milestones, and the number each must beat

The old runtime is the bar. A milestone that does not beat its number is stopped and said so.

| # | Milestone | Number to beat (old runtime, RTX 2080 Ti) | Source |
|---|---|---|---|
| 1 | First screens (profile picker, logo, postcards) drawn by ours, old runtime unused | 60.0 fps, 16.7 ms a frame, with at most 0.1 to 2.4 ms a frame of CPU preparation and 0 MB copied when nothing changed | `logs/t011-a.log`, frame lines |
| 2 | Compute and copies: the first dispatches, texture-to-texture copies, read-back as an explicit command | same screens, same numbers, no `UNSUPPORTED` line left for them | census |
| 3 | World depth: mesh shaders, indirect draws, depth targets; picture is depth only | U for depth alone in Vader. Indicative: 14.5 ms for culling and geometry lists in the sibling port, which is not Vader | `title-frame.md` 1.4 |
| 4 | G-buffer: five or six targets, bytes exact | same remark; the whole frame is the test from here on | |
| 5 | Lighting, fog, transparents, temporal pass: a full frame on the terrace | **55.7 ms between presents** (median of 10) | `artifacts/session-1201/measure.txt` |
| 6 | Streaming (page mappings), several queues side by side, ray tracing | indoor route: 69.8 to 75.6 ms a frame, 26,987 to 27,520 MB private, 9,689 to 9,922 MB on the card | `how-vader-works.md` |

Only milestones 1, 5 and 6 have a number measured on Vader. For 3 and 4 the stop rule is the frame of
milestone 5: if the partial frame already costs more than the old whole one, stop.

## Unrun

Everything Windows since 527c98502: every file under `host/`, the write watch, the kernel reads and copies of
`memory/title.rs`, the hooks in `victory-hle` (protections, views kept in books, the console's pipes, the title's
image). They were type-checked with clippy for `x86_64-pc-windows-msvc` from Linux, which says nothing about
what they do. Tested on Linux: state translation, root layout and user data, table plans from the container's
list, views and samplers, blocks and fences, barrier planning, geometry, the copy of tiled textures against the
layout library's tiler, the ledger by page, placed textures, the two planes of a present, recording and replay.
Not tested anywhere: the trace that finds computed indices (it needs a real container).
