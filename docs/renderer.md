# Our renderer (`crates/vader-gpu`)

Selected with `VADER_RENDERER=1`. Unset, the old runtime (`victory-gpu`) is used and nothing changes.
Status on 2026-12-01, branch `work/vader-renderer` from `vader-0.1.1`: **the front end is written and
tested on Linux; the Windows host clears and presents; draws are refused by name. Nothing has run on
Windows.** The first milestone below is not reached yet.

## The rules

1. **Memory by what the title says.** Page protections say which processor may write; a resource's
   creation flags say what the card does with it. Every byte has one owner:
   - *CPU writes, card reads*: title memory owns it. The card gets a copy at release points (a
     submission that names it): all of it the first time, then only pages the kernel's write watch
     reported.
   - *Card only* (targets, depth, what shaders write): card memory owns it. Title memory holds an
     address for it and no bytes.
   - *Both*: explicit, small, rare. Not written yet; `Map` of a card-owned resource says so.
   No mirror is kept. Nothing is compared. A range the kernel does not watch is copied whole and
   counted (`unproven` in the log line of each present): that number decides when a better proof is
   needed.
2. **One frame graph.** A list call becomes one typed command when it is called. A closed list is one
   recording. A submission replays each recording once. No second recorded form.
3. **Lifetimes by fences.** A recording holds what it names. The host keeps every step of a submission
   until its fence is reached. A signal or a bottom-of-pipe write happens behind the work ahead of it,
   never before.
4. **`unsafe` in named modules only**: `abi::object`, `abi::read`, `abi::layout`, `memory::title`,
   `host::raw`, `host::d3d`. The crate denies `unsafe_code` everywhere else.
5. **Files below 600 lines; every mechanism names the title behaviour that forces it** (the first lines
   of each module).

A call that is not served fails once, loudly, with its name and the shape of its arguments
(`UNSUPPORTED by vader-gpu` in the log), and is counted after that. A draw recorded behind such a call
is dropped, not drawn from incomplete state. Every 2^n-th and every 600th present logs the census: each
call the title made, by name, with how many were served and how many refused.

## Interface table

"Old" is what `victory-gpu` serves at the tag: the upper bound of what the title needs. Which of these
the first screens call is **not known by name**: the boot logs count calls (33 list calls in 2 lists, 3
submissions, 1 present a frame; 4 to 11 draws) and do not name them. The census of the first run on
Windows gives the real list.

| Object | Old serves | Ours | Not served yet (refused by name) |
|---|---:|---:|---|
| Device | 46 | 36 | `CreateGraphicsPipelineState` (plain form), `GetCustomHeapProperties`, `CreateQueryHeap`, `CreateCommandSignature`, page pools (2), `GetResourceAllocationInfo2`; answered but empty: console sampler form, views of memory the title placed (2) |
| Queue | 12 | 11 | `CopyPageMappingsBatchX` (streaming); `Wait` for a value only later work sets |
| List, recorded | 61 | 41 | `Dispatch` (3 forms), mesh dispatch (2), `ExecuteIndirect`, copies (6), resolve, query data, depth bounds, depth order, shading rate, sample mask |
| List, executed by the host | — | clears of colour targets | **draws**, depth clears |
| Fence | 5 | 5 | |
| Resource, heap | 6 | 6 | aliased resources with two owners are refused at creation |
| Descriptor heap | 3 | 3 | |
| Allocator | 2 | 1 | allocation callback |
| DXGI (device, adapter, factory, output) | 7 | 7 | |
| `d3d12_xs.dll` exports | 6 | 6 | |

Accepted with a stated reason and nothing recorded: barriers (the host derives states from use), root
signatures on lists (shaders bind through user data and the heaps), pipeline syncs (one queue in order).

What the host still lacks for a draw, in the order to write it: (1) root signature and pipeline state
from `pipeline::layout` and the stream state; (2) the mirror of the view and sampler heaps
(`descriptor::Heap::release` already gives the changed slots); (3) upload of title-owned textures,
detiled by `victory-formats` (`resource::footprint::texture`), formats of `format.rs`; (4) upload of
vertex, index and constant data (`Resource::release`), user data from `pipeline::layout::user_data`.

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

Everything Windows: the host (`host.rs`, `host/d3d.rs`, `host/raw.rs`), the write watch and
`ReadProcessMemory` paths of `memory/title.rs`, the switch's two tests in `victory-hle` (that crate's
tests do not build on Linux), and any start of the title with `VADER_RENDERER=1`. They were type-checked
with clippy for `x86_64-pc-windows-msvc` from Linux, which says nothing about what they do.
