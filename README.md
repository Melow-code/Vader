# VIctory-Neo

**The Xbox Series build of the title, running natively on a Windows PC from
your own files: 33 frames a second at 2560x1440 on an RTX 3090 Ti, 66 on
screen with frame generation.**

<table>
  <tr>
    <td width="50%"><img src="https://github.com/KyleS98/VIctory-Neo/releases/download/readme-pictures/neo-bathroom-mirror.jpg" alt="The first house's bathroom from the door: the mirror over the sink shows the character's face"><br><sub>The first house: mirrors reflect</sub></td>
    <td width="50%"><img src="https://github.com/KyleS98/VIctory-Neo/releases/download/readme-pictures/neo-deck.jpg" alt="The deck behind the first house, looking over the water to the islands"><br><sub>The deck behind the house</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="https://github.com/KyleS98/VIctory-Neo/releases/download/readme-pictures/neo-cell.jpg" alt="The prologue's cell: the character at the window, the evening sun on her hair"><br><sub>The prologue's cell</sub></td>
    <td width="50%"><img src="https://github.com/KyleS98/VIctory-Neo/releases/download/readme-pictures/neo-bathroom-sink.jpg" alt="A cutscene at the bathroom's sink, sunlight on the basin"><br><sub>A cutscene at the sink</sub></td>
  </tr>
</table>

<sub>This build's own picture on one PC (GeForce RTX 3090 Ti, Series X profile
at 2560x1440 from a 1280x720 scene with DLSS, AMD FSR 3 frame generation),
grabbed from the game's window and scaled to 1920x1080. The numbers at the top
left are the frames rendered and shown each second. The pictures are not in
the source tree: [docs/asset-policy.md](docs/asset-policy.md).</sub>

VIctory-Neo is a build of [VIctory](https://github.com/Marvisak/VIctory), the
compatibility layer that runs an Xbox Series title natively on Windows. The
title's own x86-64 code runs on your processor; the layer provides the
console's system calls and translates its graphics to Direct3D 12. Neo takes
the newest work of the projects it is [built on](#built-on), measures every
change in the game, and keeps what holds.

> **No game files are here, and none ever will be.** You need your own legally
> obtained dump of the title's Xbox Series build v1.0.2.1. This project is not
> affiliated with or endorsed by the title's developer or publisher, nor by
> NVIDIA or AMD. See [docs/asset-policy.md](docs/asset-policy.md).

## Where it stands (29 November 2026)

| | |
|---|---|
| **Runs** | The boot screens, the account picker, the opening cutscene and the prologue's cell, in order; the first house and its deck from a save. Further play is the work of the projects this is built on (to the first boat mission) and is not measured here yet. |
| **Speed** | On an RTX 3090 Ti with a Ryzen 9 9950X3D: **33 to 34** frames a second rendered and **66 to 68** shown at 2560x1440; **38 to 39** at 1920x1080 on the Series S profile. [The table](#frame-rates) has the scenes. |
| **Picture** | Characters, hair, clothes, textures, sky, sun and shadows are drawn. Mirrors reflect. On an NVIDIA card no shader of the title is left untranslated. |
| **Light** | The title's own ray tracing does not run fast enough yet. An estimate stands in for bounce light and reflections: rooms are lit, reflections are blurry. |
| **Upscaling and frames** | DLSS upscaling and frame generation on every RTX card (20, 30, 40, 50). The frames in between are made by AMD FSR 3, built in: it is what the pictures and numbers above use, on an RTX 3090 Ti. NVIDIA's own DLSS frame generation runs on RTX 40 and 50, and on RTX 20 and 30 through an optional mod. Not on Radeon or Arc yet: here FSR 3 frame generation runs only together with DLSS. [Quick start](#quick-start) has the commands. |
| **Input** | A controller, or keyboard and mouse: the mouse aims the camera directly (no stick in between), a PC key layout, and the game's prompts show the keys you press. |
| **Needs** | Windows 10 or 11, a Direct3D 12 card with mesh shaders (measured on NVIDIA RTX; AMD runs, with less attention), 32 GB of RAM, a card with 16 GB to be comfortable, an SSD. |
| **Not right yet** | [The list](#what-is-not-right-yet): no ray tracing, title cards under frame generation, dark screens, 8 GB cards, memory. |

## Quick start

You need: Windows 10 or 11, a Direct3D 12 card with mesh shaders and shader
model 6.6 (measured on NVIDIA RTX; AMD runs, with less attention), 32 GB of
RAM or more, an SSD, [Rust](https://rustup.rs) and the Visual Studio Build
Tools with "Desktop development with C++".

```powershell
git clone https://github.com/KyleS98/VIctory-Neo
cd VIctory-Neo
cargo build --release --locked -p victory
target\release\victory.exe play "D:\MyDump\game_scarlett_master.exe" --series-s
```

Put the path of **your** `game_scarlett_master.exe` in the last line. That is
all: the settings these numbers were measured with are built in.

**Make the shaders ahead, once** (15 to 20 minutes on 32 threads; the first
play then does not stutter through them). Add `--preload` to the line you
will play with:

```powershell
target\release\victory.exe play "D:\MyDump\game_scarlett_master.exe" --series-s --preload
```

**The pictures above** are the Series X profile at 2560x1440 from a 1280x720
scene, with frame generation:

```powershell
target\release\victory.exe get-dlss
target\release\victory.exe get-fsr
target\release\victory.exe play "D:\MyDump\game_scarlett_master.exe" --res 1440 --dlss performance --framegen 2 --fg-type fsr
```

**Frame generation on every RTX card, 20 and 30 included** (AMD FSR 3 makes
the frames in between, DLSS does the upscaling; 72 shown here on the
Series S profile). No mod is needed for it:

```powershell
target\release\victory.exe get-dlss     # once: NVIDIA's DLSS files, from NVIDIA's GitHub
target\release\victory.exe get-fsr      # once: AMD's FSR 3 files, from AMD's GitHub
target\release\victory.exe play "D:\MyDump\game_scarlett_master.exe" --series-s --dlss quality --framegen 2 --fg-type fsr
```

It runs only together with DLSS. Without DLSS (`--dlss off`, a Radeon, an
Arc) `--framegen` is taken and does nothing yet: a run here with
`--framegen 2 --fg-type fsr` and no DLSS showed its 38.9 rendered frames and
no others.

On an RTX 40 or 50, `--framegen 2` (or more, on an RTX 50) uses NVIDIA's own
DLSS frame generation instead; that was not measured here. NVIDIA's library
turns it down on older cards: on the RTX 3090 Ti here it logs "Disabling
DLSS-G since it is not supported on current hardware", and the layer uses
FSR 3 (`--fg-type fsr` asks for FSR 3 on any card).

**Up to 132 on screen on an RTX 20 or 30, with a mod.**
[MFG Unlocker](https://github.com/dashdogy/MFG-Unlocker) is someone else's
mod (MIT licence, not signed): it lets DLSS frame generation, and more than
one generated frame per real one, run on RTX 20 and 30 cards. The launcher
fetches the release it was written for and checks it against its published
SHA-256 (`get-mfg`); it is loaded into `victory.exe` only when you turn it on:

```powershell
target\release\victory.exe get-dlss
target\release\victory.exe get-mfg
target\release\victory.exe play "D:\MyDump\game_scarlett_master.exe" --series-s --dlss quality --framegen 4 --fg-type dlss --set VICTORY_MFG_UNLOCKER=1
```

`--framegen` takes 2 to 6; F1, MFG UNLOCKER switches it on and off later.
Backspace opens the mod's own menu, which also opens by itself on its first
start. **The trade-off:** DLSS frame generation costs this card more than
FSR 3 does (22 to 24 real frames a second instead of 27), and frame
generation never makes the game answer faster: at 4x you see 92 frames a
second, but the game still reacts at about 22. For the quickest response
use FSR 3 at 2x, or no frame generation (39). Keep the shown rate under your
monitor's refresh rate.

- **Without the preload the first launches are slow, and that is expected.**
  The first start translates the title's shaders (minutes) and the driver
  compiles each pipeline the first time it is drawn. Each launch writes down
  what it needed, so it gets smoother over the first two or three.
- **A launch may end while it loads** (the title's own watchdog: a write to
  address 0 at `+0x23cf683` in the log). It happens most on the first start
  of a new build; start it again.
- **The first start asks once whether to download NVIDIA's DLSS files**
  (RTX cards). Either way works: in the cell DLSS Quality measured 31.4 and
  Performance 31.7 against 30.9 without it (on the build of 27 November).
  The card's time there goes to the number of commands, not to pixels.
- **Known crash, with a way round it:** with AMD's FSR 3 files fetched and
  `--dlss off`, the start prepares FSR 3 and the program ends during the boot
  screens ([report](https://github.com/trustno1-coder/VIctory-NVIDIA/issues/459)). Add `--no-framegen-ready`.
- **F3** shows the stats panel, **F1** the settings menu (console profile,
  picture size, frame rate cap, the light estimate and the main switches).
- Nothing is written into your game folder: caches, saves, settings and logs
  are under `%LOCALAPPDATA%\victory`.

Other ways to run it:

| | |
|---|---|
| `victory.exe play <exe>` | Series X profile at 2560x1440: sharper, slower (23 here on the build of 27 November) |
| `victory.exe play <exe> --res 1440 --dlss performance --framegen 2 --fg-type fsr` | Series X at 2560x1440 from a 1280x720 scene, with frame generation (33 to 34 rendered, 66 to 68 shown here) |
| `victory.exe play <exe> --series-s --s-1440 --dlss performance` | experimental: the Series S profile with a 2560x1440 picture (38 here, 34 and 68 with frame generation). Only with DLSS Performance: another scene size stops the title at its start |
| `victory.exe play <exe> --res 1080to1440` | Series X, scene at 1920x1080 (26 here) |
| `victory.exe play <exe> --series-s --fps 30` | the title's own frame rate |
| `victory.exe play <exe> --series-s --set VICTORY_MOUSE_CAPTURE=1 --set VICTORY_PAD_KEYS=pc` | keyboard and mouse (below) |
| `victory.exe play <exe> --series-s --set VICTORY_X=1` | add or override a switch |
| `scripts\play-foxhound.ps1 -Exe <exe> -SeriesS` | the same from PowerShell, with a log file |

**DLSS** (every RTX card), **AMD FSR 3 frame generation** (every RTX card:
it runs only together with DLSS) and **DLSS frame generation** (RTX 40 and
50 by NVIDIA's rule; RTX 20 and 30 with the mod above) come with the tree
this is built on. Their files are
NVIDIA's and AMD's, under their licences, fetched from their own GitHub by
`victory.exe get-dlss` and `get-fsr` and never part of this repository;
[docs/dlss.md](docs/dlss.md) has the details.

### Keyboard and mouse

For play with keyboard and mouse, add two switches to the line you start
with:

```powershell
targeteleaseictory.exe play "D:\MyDump\game_scarlett_master.exe" --res 1440 --dlss performance --framegen 2 --fg-type fsr --set VICTORY_NATIVE_MOUSE=1 --set VICTORY_PAD_KEYS=pc
```

**`VICTORY_NATIVE_MOUSE=1`: the mouse aims the camera directly.** The
title takes its camera from a controller's right stick alone; this puts the
mouse's raw counts into the camera instead, so there is no cap on how fast
you turn, no dead zone and none of Windows' pointer acceleration, and the
sensitivity drops by itself while aiming down sights. `[` and `]` change the
sensitivity while you play (`VICTORY_MOUSE_SENS`, 0.0015, keeps one), F5
lets go of the mouse and takes it again (it is let go by itself in pause,
on the map, in shops and in F1), the weapon wheel is picked with the mouse
and stepped with the scroll wheel, and in the driver's seat W and S are
throttle and brake, Left Shift and Left Ctrl tip the vehicle and F6 turns
the camera's own re-centring on and off. Also `VICTORY_MOUSE_INVERT_Y=1`.
It hooks the title's build 1.0.2.1 and is off unless asked for. Played by
hand on an RTX 3090 Ti on 29 November.

**The game's prompts show your keys.** With a key layout or native mouse
aiming on, the button pictures in the game's prompts are drawn as the keys
and mouse buttons that press them in your layout (Shift, Space, F, LMB,
RMB, Tab, the mouse for the camera). A start with a controller alone shows
the Xbox buttons as before, with nothing of the title changed;
`VICTORY_PROMPTS=gamepad` keeps them in any case, `VICTORY_PROMPTS=keys`
forces the keys. Prompts that animate (hold to do) keep their own pictures.

**`VICTORY_PAD_KEYS=pc`** gives the keyboard this layout (the names are
the Xbox buttons; what each does is the game's choice):

| Key | Button | Key | Button |
|---|---|---|---|
| W A S D | left stick | Left Shift | A |
| Space | X | F | Y |
| R | B | Tab | LB |
| Q or E | RB | Left Ctrl | left stick's press |
| C or H | right stick's press | V | View |
| Enter | A | Backspace | B |
| Esc | Menu | arrows | D-pad |

`VICTORY_PAD_KEYS=pc,G=Y,Space=A` changes single keys.

Without native aiming the mouse can still be the right stick
(`--set VICTORY_MOUSE_CAPTURE=1`, or F1, MOUSE CAPTURE): it turns the camera
as a stick does, the left button is the right trigger, the right button the
left one. Its feel: `VICTORY_MOUSE_LOOK_SPEED` (pixels a second that are the
whole stick, 2400: lower turns more for the same hand),
`VICTORY_MOUSE_LOOK_DEADZONE` (percent, 20), `VICTORY_MOUSE_LOOK_VERTICAL`
(percent; negative turns up and down round), `VICTORY_MOUSE_LOOK_BANK`
(milliseconds of full turning kept after a fast flick, 350),
`VICTORY_MOUSE_LOOK=0` (off).

## Frame rates

Measured on one PC: **GeForce RTX 3090 Ti 24 GB** (driver 616.92), Ryzen 9
9950X3D, 64 GB RAM, Windows 11. Frame rates are the layer's own count (F3
shows it), medians over the 5-second readings of a run, hands off. Two runs
of one build differ by up to half a frame a second.

On the build of 29 November (this one):

| Scene | Profile | Frames a second |
|---|---|---|
| Prologue, the cell (4,700 to 4,900 draws a frame) | Series X at 2560x1440, DLSS Performance (the scene 1280x720), AMD FSR 3 frame generation | **33 to 34 rendered, 66 to 68 shown** (runs of 33.2, 33.5, 33.5 and 33.8; frames of 29 ms at the median, 37 at the 95th percentile, 41 at the 99th) |
| The first house's bathroom, by view | the same | 26 to 31 in play, 37 in its close shots |
| The deck behind the house | the same | 25 to 28 |
| Prologue, the cell (4,400 draws a frame) | Series S at 1920x1080, no DLSS | **38 to 39** (37.9 and 38.9; frames of 26 ms at the median, 31 at the 95th percentile, 33 to 35 at the 99th) |
| Prologue, the cell | Series S at 1920x1080, DLSS Quality and AMD FSR 3 frame generation | **36 rendered, 72 shown** (one run; frames of 27 ms at the median, 37 at the 95th percentile). In this run the pictures on the cell's wall came and went: see below |

Measured on earlier builds, not again since:

| Scene | Profile | Frames a second |
|---|---|---|
| Prologue, the cell | Series S, DLSS Quality and DLSS frame generation through MFG Unlocker (a mod), 2x / 3x / 4x / 6x (27 November) | 24 / 23 / 22.5 / 22 rendered; 48 / 72 / 92 / 132 shown |
| The first house, from a shared save | Series S at 1920x1080 (28 November) | 27 to 31 by view |
| Prologue, the cell | Series X, scene 1920x1080, 2560x1440 out (27 November) | 26 |
| Prologue, the cell | Series X, native 2560x1440 (27 November) | 23 |

No crash and no lost graphics device in the runs these numbers come from,
apart from launches that ended while loading (see [Quick start](#quick-start));
well over a hundred runs in three days, 3 to 6 minutes each, hands off.
Keyboard and mouse were checked by a script in one scene. Long sessions and
play by hand are **not measured here yet**.

On the same PC, fxceless/victory-fork's `main` of 28 November ran the same
cell at 17 to 19 frames a second.

## What is not right yet

- **No ray tracing.** The title traces its indirect light, reflections and
  some shadows itself, and no layer runs that fast enough yet. An estimate
  stands in for indirect light and reflections (foxhound's work): rooms are
  lit, reflections are blurry, lamps cast no shadows of their own. Mirrors
  reflect without it (below). `VICTORY_BVH_BUILDER=1` with
  `VICTORY_BVH_SIZE_COPY=1` runs the title's own rays: in the first house the
  room is then lit as it should be, at 28 to 31 frames a second where the
  estimate runs 42, and 13 to 24 where it runs 34 (Series S, DLSS Quality,
  on the build of 28 November).
- **A room is dark while no window is in the picture.** The estimate works
  from what the picture shows: with the window behind the camera the room
  gets little light, and it brightens when the camera turns.
- **Haze through windows.** Bright views through glass (the cell's window)
  are smeared; cause not found yet.
- **Pictures on walls come and go in some runs.** The photo and the sheets
  of paper on the cell's wall vanish for seconds at a time in about half the
  runs at 2560x1440 (10 of 17 on the Series X profile since 28 November) and
  in a few on the Series S profile (2 of 17); in the other runs they never
  do (three runs grabbed fifteen times a second: there in all 4,097 grabs).
  It is so before and after the merge of 29 November, with and without DLSS
  and frame generation. Cause not found yet.
- **Title cards tear with frame generation.** The opening's "NINE MONTHS AGO"
  is torn where the scene moves behind the letters, in grabs taken eleven
  times a second; without frame generation it is whole. The title paints
  that card into the scene's own picture, so the generator moves it with the
  scene. The interface proper (HUD, prompts, subtitles) is a plane of its
  own and is not affected.
- **Screens that should glow are dark** (a phone's screen in the opening).
  By gtport646's finding ([issue 3](https://github.com/KyleS98/VIctory-Neo/issues/3))
  the title scales what glows by what its rays found of the room, which
  without the rays is nothing; not confirmed in this tree.
- **Cloth looks faceted** in some close shots (a T-shirt's folds show their
  triangles, as in the picture at the sink above). Not looked into yet, nor
  compared with the console.
- **Cards with 8 GB.** The card goes over its budget after a scene change,
  Windows then pages its memory and the frame rate falls to 2 or 3
  ([issue 10](https://github.com/KyleS98/VIctory-Neo/issues/10)). Held to a
  7 GB budget on the test card, the layer ends at 7.1 GB with 1.6 GB of it
  free space inside the 64 MiB blocks textures are cut from, which go back
  to Windows only when empty. **To try on such a card:**
  `--set VICTORY_TEXTURE_POOL=0 --set VICTORY_SLOT_EVICT=1` (every texture
  an allocation of its own: 5.6 GB in the same run, 1.5 frames a second
  less on a card that pages nothing), and no `VICTORY_TEXTURE_BUDGET_MB`.
  Not confirmed on a card of 8 GB yet. Cards with 16 GB kept room in the
  reports that came after the fix of 29 November (below); 12 GB is not
  measured here.
- **A dark patch on a wall, in some runs.** In about one run in eight (on
  28 November 7 of some 55, on builds with and without the changes below), the
  wall to the left of the character in the cell shows a dark patch with
  blocky edges for the whole run; cause not found yet.
- **Windows seen from a dark room are very bright**, with a wide glow: the
  room gets less light than the title's own rays would bring it, and the
  picture is exposed for the room.
- **Hitches** when the title streams a new scene in, and during the first
  launches while shaders are translated and pipelines made (see below).
- **Rendered frames stop at 60 a second.** The title steps its world at
  least one frame of its own rate, 30, however short the frame was, so above
  30 it ran fast. `victory play` now gives it the rate 60 (as its own code
  takes it; `VICTORY_FRAME_INTERVAL_MS=16.667`), and the game keeps its
  speed up to 60 rendered frames a second: the same loop of an idle
  animation took 7.43 s at 36.9 frames a second, 7.33 s at 30, and 6.07 s at
  36.8 without the setting (measured on the build of the morning, at 37). `--fps 30` is the title's own rate. (Frames made
  by frame generation do not count.)
- **Frame generation adds latency** (about one rendered frame), as it does
  in any game, and its in-between frames can smear fast motion.
- **Memory.** On this PC it takes 36 to 42 GB of RAM (44 to 46 GB at
  2560x1440 with frame generation; one run there was stopped with 273 MB
  left), with a 24 GB card that it fills with textures. Close what you can. foxhound measures 20 GB in use
  (28 GB committed) on a 32 GB PC with a 12 GB card.

## What Neo adds

What Neo does on top of the tree it is built on, each change measured in the
game. The full list, with the numbers of each, is in
[docs/neo-changes.md](docs/neo-changes.md).

- **Every compute program of the title runs on NVIDIA cards.** That tree's
  `main` refuses 38 of them on a 32-lane card since two stricter rules in
  its translator: the reflections' ray prepass, the temporal resolves, the
  particles' updates, the shadows' classification. Merged as it was, rooms
  came out white here and the sun did not reach characters. Neo takes both
  rules back out and carries a pull request of that tree (merged there since)
  that gives 17 of those programs an exact form. A full preload leaves no shader untranslated.
- **Rooms lit as they should be.** A table the title's lighting reads was
  never filled (a loop cut short), and everything lit indirectly came out
  at half to two thirds of its light. Filled, the cell's walls are 40 %
  brighter and the first house is close to the console's. Found by
  gtport646.
- **Mirrors reflect.** The title draws what a mirror shows as a second view;
  two faults kept it empty and then black. The fix of the second went to
  that tree as a
  [pull request](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/1762)
  and was merged there on 29 November.
- **A full card frees its textures while the PC is short of memory.** On
  PCs with 32 GB or less the card's own limit was not enforced, new textures
  waited and walls stayed black
  ([issue 7](https://github.com/KyleS98/VIctory-Neo/issues/7)).
- **The layer's threads stopped standing in each other's way**: 30.7 to 39
  frames a second in the cell on the Series S profile, about half of it
  from where the threads run on a processor of two dies.
- **The game keeps its speed above 30 frames a second**, up to 60 rendered.
- **Rooms without the white glow**: reflections indoors and the dust in the
  air are held to the light around them.
- **2560x1440**: the interface at the right size, and the Series S profile
  with a 2560x1440 picture as an experiment.
- **A pipeline cache left by other launches is dropped once** (it drew a
  shirt without its print), and **the Series S profile keeps the title's
  own upscaler** where no DLSS is set up (28.5 to 30.9).
- **Carried pull requests** of that tree and of this one, with what each
  measured here: see the list and [Built on](#built-on).

## Built on

Neo is the newest link of a chain, and nearly all of the code is other
people's:

- **[Marvisak/VIctory](https://github.com/Marvisak/VIctory)**: the loader, the
  runtime, the Direct3D 12 back end and the shader recompiler.
- **[fxceless/victory-fork](https://github.com/fxceless/victory-fork)** and the
  people whose pull requests it carries: where most of the layer grew up.
- **[readmet3xt-lab/foxhound](https://github.com/readmet3xt-lab/foxhound)**:
  the base that first held 30 frames a second: list calls translated on
  eight threads, work done on the card instead of waited for, the light
  estimate, fewer stalls.
- **[trustno1-coder/VIctory-NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA)**:
  the tree this one is taken from (its `main` of 2026-11-29, `f9dfb76f`,
  merged in whole): the launcher
  built into the program, the F1 menu, the stats panel, DLSS and frame
  generation, and the pull requests of its contributors.
- **Ahyildiz** ([#818](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/818):
  the reflections held indoors) and **ballsimulation**
  ([#501](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/501): the big
  card copies compared where written lately, in the tree and off unless
  asked for), whose open pull requests to that tree are carried here.
- **Remorc-e** (541: the interface's size at 2560x1440), **CowboyBingus**
  (1161), **Mikael Järvinen** (1014), **shreezzz** (1038),
  **BlackBookOfficial** (394) and **Ethan Anderson** (1094), whose open pull
  requests to that tree are carried too, and **gtport646**, who found the
  shader bins' fault and wrote it up here.
- **aventureroestelar-source**, whose
  [pull request 1504](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/1504)
  to that tree (wave64 programs folded exactly onto 32-lane cards; merged
  there on 29 November) is what lets Neo run every compute program of the
  title on an NVIDIA card. **MaroonCoffee** and **lyufeng000**, whose native
  mouse aiming (that tree's pull requests 1570 and 1356) is what makes the
  game playable with a mouse here, and **MMaddoux** and **Xiaobonor** for
  the key prompts (1610, after Marvisak/VIctory 3433, and 2134).
  **RomanFama592**, whose open
  [pull request 1944](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/1944)
  for cards of 8 GB is carried here.
- **Melow-code**, for five pull requests here: two flags of the scalar
  instructions ([8](https://github.com/KyleS98/VIctory-Neo/pull/8), after
  TaynanGT's in Vice-Tay, and [12](https://github.com/KyleS98/VIctory-Neo/pull/12)),
  BC7 indices in BCPack ([13](https://github.com/KyleS98/VIctory-Neo/pull/13)),
  ten faults of the wave64 fold ([14](https://github.com/KyleS98/VIctory-Neo/pull/14)),
  and the list of the five fixes of that
  tree Neo was missing most ([9](https://github.com/KyleS98/VIctory-Neo/pull/9):
  the trees' culling, the transmission tiles, the faces, the ambient depth,
  the depth planes' views; their authors are EspressU, xss3009,
  Victorywillbeours222, JoeY54 and ghptc). **ZBZD-p**, whose precompile
  filter came here twice, through that tree and as
  [pull request 4](https://github.com/KyleS98/VIctory-Neo/pull/4).
- **blazko88700**, whose log and clip from a Radeon RX 6900 XT
  ([issue 7](https://github.com/KyleS98/VIctory-Neo/issues/7)) showed the
  card that never freed its textures, and **Luca121**, who found and fixed
  the same fault in that tree at the same time
  ([1772](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/1772)).
  **PACDevX** and **ItzAdoman** for measured reports from an RTX 3090 and a
  Radeon RX 6600.
- And everyone those name: avatarmanz, DexNom, Belobug, Vice-Tay and more.
  Their READMEs are kept here: [VIctory on NVIDIA](docs/README-nvidia.md),
  [foxhound](docs/README-foxhound.md), [fxceless](docs/README-fxceless.md),
  with what each found in [docs/findings.md](docs/findings.md).

Before 2026-11-27 `main` held an earlier snapshot of fxceless's line. It is
still in `main`'s history, and our frame-rate work on that line (20 to 22
frames a second in the same cell, with a print missing from the picture) is
on the `integration/*` branches.

## Reporting a problem

Open an issue with your card, driver, processor, RAM, the command you ran
and what you saw, in words. The log of a run is under
`%LOCALAPPDATA%\victory\logs`; attach it, it holds no game data. **Never
attach anything from the game**: no files, dumps, shader dumps or
screenshots.

## License

GPL-3.0-or-later, as VIctory. See [LICENSE](LICENSE); the one file that is
not covered is named in [docs/asset-policy.md](docs/asset-policy.md).

Much of this code, in every link of the chain, was written with AI
assistance (here: Claude Code).
