# 16 GB of RAM and 8 GB cards

Who holds the memory, what the memory profile changes, and what is not known.
Numbers: **M** measured (2026-11-29: VIctory-Neo `ab89c8d7`, Series X, 1440p
DLSS quality, RTX 2080 Ti 11 GB, 32 GB RAM; and three Series S logs of
`bdc3f389` on the same PC), **C** a cap in the code, **D** deduced. None of
the savings below was measured in the game.

## RAM

| What | Series S | Series X | |
|---|---:|---:|---|
| The title's heaps (private) | 2,700 MB | 4,600 MB | M (log; a comment on an earlier run) |
| The title's physical pages (a section, not private) | 3,977 MB | 6,100 MB | M, reserved |
| Audio memory | 251 MB | 251 MB | M / D |
| **The title** | **6.9 GB** | **11.0 GB** | console limits 7.8 and 13.8 GB |
| Shared with the card (DXGI non-local) | 4.8 to 6.7 GB | not logged | M |
| of it the CPU's side of card buffers | 1,820 MB | 2,110 MB | M |
| of it our caches, all full | 3.9 GB | 3.9 GB | C |
| Rust heap, shaders, pipelines, driver | 2.5 GB | 3.2 GB | D |
| In memory, the process | not logged | 21.7 GB | M |
| Private, the process | not logged | 26.5 GB | M |

The card's own memory is counted in the private bytes about 1:1 on NVIDIA
(skornuta's finding): 9.2 GB of the 26.5.

**Series S on 16 GB** fits by the model (12.7 of some 13.2 GB), with nothing
to spare. **Series X on 16 GB does not**: the title's 11 GB and what we cannot
give back are over what Windows leaves, so Windows pages about 4 GB of the
title's own memory. It may run; it will not be smooth because of anything
here. Nothing of the title's memory can be let go by us: its contents are the
title's. Whether the title ever frees physical pages was in no log; it is now
counted (`physical pages:` in the log).

## The card (Series X, 9,174 MB)

| What | MB | |
|---|---:|---|
| Textures the title fills | 4,500 to 5,000 | D (5,039 on Series S, M) |
| Card copies of title buffers | 2,110 | M |
| Render targets | 1,000 to 2,100 | D |
| Holes of the texture blocks | 1,339 to 1,465 | M |
| Kept for targets not made yet (not allocated, refused to textures) | 1,000 | M |

## The profile

`VICTORY_MEMORY_PROFILE`: `auto` (unset), `off` (all as on a large PC with a
large card, no places in holes, no `targets.txt`, no line of free memory), `<RAM GB>` or `<RAM GB>/<card GB>` to stand in for a smaller PC.
The log's first `memory profile` line says what was chosen. A switch of its
own decides over it (`--set NAME=VALUE` with `victory play`).

| | RAM < 24 GiB | < 40 | more | Switch |
|---|---:|---:|---:|---|
| Copy sources kept (two kinds) | 2 x 128 MB | 2 x 256 | 2 x 1,024 | `VICTORY_UPLOAD_POOL_MB` |
| 64 KiB buffers made ahead | 512 | 1,024 | 4,096 | `VICTORY_BUFFERS_AHEAD` |
| Send memory kept | 128 MB | 256 | 768 | |
| Exact views' pool | 64 MB | 128 | 320 | `VICTORY_EXACT_POOL_MB` |
| Staging blocks kept | 2 | 4 | 8 | |
| Staging in the air of textures nobody waits for, at most | 384 MB | 1,024 | 8,192 | `VICTORY_STAGING_MOST_MB` |
| The CPU's side of card buffers is pageable | yes | yes | no | `VICTORY_CARD_CPU_HEAP` |
| Shaders in a mapped file | yes | yes | no | `VICTORY_SHADERS_COLD` |
| Allocators and scratch trimmed, budgets packed | yes | yes | no (yes on a card < 9 GiB) | `VICTORY_ALLOCATOR_TRIM`, `VICTORY_BUDGET_PACK` |
| Uploads rationed under (free RAM) | 768 MB | 1,024 | 1,536 | |

| | Card < 9 GiB | < 13 | more | Switch |
|---|---:|---:|---:|---|
| Textures of 64 KiB and less at 4 KiB (NVIDIA only) | yes | yes | no | `VICTORY_POOL_SMALL` |
| Narrowest range, emptiest blocks first | yes | yes | no | `VICTORY_POOL_TIGHT` |
| Placed in holes once they hold | 192 MB | 384 | 1,024 | `VICTORY_TEXTURE_PLACES` |
| Idle textures evicted although slots show them | yes | no | no | `VICTORY_SLOT_EVICT` |
| Empty texture blocks kept | 4 | 12 | 64 (16 with < 40 GiB of RAM) | `VICTORY_SPARE_BLOCKS` |
| Kept for targets of which nothing is known | 30 % of the card | 40 % | 3,072 MB | `VICTORY_CARD_ROOM_FOR_TARGETS_MB` |

`targets.txt`, beside the pipeline library, remembers what a world's targets
held by console and resolution; from the second run on that much is kept (6,144
MB and half the card at most), and given back once 768 MB of targets, or three
quarters of what is remembered, have stood still, as before there was a file.

## What is never done

No texture is made smaller than the console profile asks: past the budget a
texture waits, and shows what it showed or nothing, never a lower level kept
for good. What can look worse: a texture evicted as idle that comes back
on screen is absent until it is uploaded again (the first frames of a turn of
the camera), and with the PC at its edge uploads nobody waits for come at 16
MB a frame. The `memory watch` line says when: `Short` or `Edge`.

## Trying it

On an 8 GB card: `--series-s` or `--res 1080to1440`, frame generation off,
nothing else set; then once each with `--set VICTORY_POOL_SMALL=0`,
`--set VICTORY_SLOT_EVICT=0` and `--set VICTORY_TEXTURE_PLACES=0` if something
is wrong on screen. On a larger card, its stand-in:
`--set VICTORY_MEMORY_PROFILE=16/8 --set VICTORY_VRAM_BUDGET_MB=6800`.
`VICTORY_HOST_ROOM_MB=<n>` caps what is taken to be free. Neither takes memory
away from the PC: they show the decisions, not the paging.
Compare the `memory watch` lines five minutes into the world with
`--set VICTORY_MEMORY_PROFILE=off`.

## Looked at and left out

- `VICTORY_COMPARE_PIECES` (skornuta): this base compares 64 KiB at a time
  already.
- Blocks by size class, the fullest block first: more holes than the first
  range that fits, in the model.
- Moving idle textures on the card: eviction out of the emptiest blocks gives
  whole blocks back without a second copy and without touching descriptors in
  use.
- `VICTORY_LEVELS_ON_DEMAND`: `VICTORY_HELD_LEVELS`, on, does more (6,119 MB
  on the card for 42,853 MB of whole textures).
- Resetting freed pages of a section (`MEM_RESET`): not before a log shows the
  title frees any.
- A hard limit on the working set or the commit: the title dies of it.
