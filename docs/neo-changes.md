# What Neo adds, change by change

The full list behind the summary in the [README](../README.md#what-neo-adds): every change Neo makes on top of
the tree it is built on, in the order it was made, with what was measured for it. Measured on one PC unless
said otherwise: GeForce RTX 3090 Ti 24 GB (driver 616.92), Ryzen 9 9950X3D, 64 GB RAM, Windows 11.

Changes on top of the tree it is built on, each measured in the game on the
PC above. The first three were sent to that project as pull requests; the
others have not been sent yet:

1. **The Series S profile keeps the title's own upscaler** where no DLSS is
   set up. The title picks FSR 4 on a Series S; translated, that is the
   dearer of the two. 28.5 to 30.9 frames a second in the cell, 88 to 38 MB
   of title memory copied a frame. (With DLSS or frame generation set up the
   title's FidelityFX path is left as it is: they need it.)
2. **A pipeline cache left by other launches is dropped once.** Here a cache
   filled by launches of other configurations drew a shirt without its
   print, and a fresh one drew it right. Neo drops a cache it has not
   written its list of static samplers beside, once; every launch then
   makes those samplers in the same order. That order is what goes wrong
   on fxceless's tree ([measured](https://github.com/fxceless/victory-fork/issues/1459)),
   but on this tree pipelines with static samplers never come from the
   cache, so **the cause of the missing print here is not known yet**: the
   fresh cache is what fixed it, not the order. (Pull request in draft
   until that is tested.)
3. **The console's per-lane descriptor loops run once instead of once per
   distinct value** (a [pull request](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/458),
   in draft). The translator proves only some of these loops and runs the
   rest as loops that cost four group barriers a pass on a card whose waves
   are half as wide as the console's. A check of the loop's shape proves
   32,106 more of them: the title's commands take the card 24.4 ms a frame
   in the cell where they took 27.6 (each command timed on its own), one
   program alone 3.5 ms less. It was out of the build for a day because a
   wall in the cell showed a dark patch in 3 runs of 5 with it; the patch
   turns up as often without it (see above), so it is back in.
4. **The layer's threads stopped standing in each other's way** (28
   November). A timeline of the frame showed where they did:
   - The eight threads that record the title's lists each lost 3.3 of the
     22 ms a frame they work waiting for one lock, to hand back objects the
     title had let go of. Each now has a queue of its own.
   - On a processor of two dies the title keeps its threads on one die
     (its own choice of sixteen processors) and the layer's ran on both,
     half the time beside the title's, whose main thread's own work is the
     longest part of a frame. They now keep to the other die
     (`VICTORY_OWN_CPUS=auto`), and the lists are translated by four
     threads there where eight ran everywhere.
   - Five to eight of the title's threads at a time stood 2 ms and more in
     their write faults behind the write tracker's lock
     (`VICTORY_FAULT_UNLOCKED=1`, a switch of the tree's, now on), a store
     that faults is done beside the guard (`VICTORY_STORE_BESIDE=1`, the
     same), and a fault asks about its one page where it asked about a
     region of hundreds of megabytes (17 to 3 ms a frame of the title's
     threads' time).
   - The loop that kept the card's clocks up took a tenth of the card here
     (`VICTORY_CARD_AWAKE=0`).
   Together with the loops above: 30.7 to 38.9 frames a second in the cell,
   the same draws, the picture the same within what two runs differ by.
   What limits it now, each at about 25 ms a frame: the title's own main
   thread (22 ms of its own work), the layer's thread that prepares the
   card's work (23 ms), and the card (23 ms). (A later test took the card
   off that list: with half the pixels to draw the frame rate is the same.)
5. **The game keeps its speed above 30 frames a second**, and **keyboard and
   mouse** (both above).
6. **Rooms without the white glow** (28 November). In the first house of the
   story a terrarium's glass was a white box, a table top, a patch of floor,
   a microwave's door and a wall clock were white, and white specks stood in
   the air. Two things, both the sky's light getting into a room because the
   title's rays, which would find the walls, do not run:
   - The reflections the title resolves after tracing hold the sky's light.
     [Ahyildiz's change](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/818)
     (from TaynanGT/Vice-Tay and Serph91P's work on avatarmanz's tree, an
     idea of beloooo's) holds them to the light around; Neo has it on. With
     it the glass is clear, the snake behind it is seen, and table, floor,
     door and clock are as they should be.
   - The dust in the air takes its light from a volume the title's rays
     fill, which held the sky's light too. `VICTORY_AMBIENT_ALPHA` (new in
     Neo) bounds it as the tree bounds the air's light: in a dark part of the
     picture 20 specks without it, 3 with it.
   Each was flipped on and off inside one run, in one view, because that
   save starts in a room of its own choosing every time; on the deck outside
   the picture is the same with and without, but for a glass door that is
   darker. Neither costs frame rate that can be measured (39.3 against 39.4
   in the cell).
7. **The tree it is built on, as of 28 November** (its `main` at `63b902f`):
   frames are shown as soon as they are presented (38.5 against 37.7 here),
   the keyboard's stand-in pad reads its letter keys by their place, not
   by their letter, and there are fixes to shaders and to the loader. One of its new defaults is left off: the memory stack
   (`VICTORY_SLOT_EVICT`, `VICTORY_ALLOCATOR_TRIM`, `VICTORY_BUDGET_PACK`)
   ran 38.5 frames a second here where 39.4 ran without, and the process
   held as much memory either way.

8. **Mirrors reflect** (28 November, evening). The bathroom mirror of the
   first house showed the sky. The title draws what a mirror shows as a
   second view of its own, and two things kept that view empty and then
   black:
   - The title marks the mirror's pixels by writing the view's depth image
     from a pixel program, in the same list of commands that then draws the
     view against it. The layer keeps such writes beside the depth image and
     brought them over only when the list closed, so every draw of the view
     was tested against the image as it had been and drew nothing. They are
     now brought over before the next draw that tests against the image.
     (invismann's
     [pull request 1541](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/1541)
     to the tree this is built on does the same thing more generally, found
     independently; it had not been tied to mirrors.)
   - The title lights the view from the probes its rays fill, so without
     the rays the view had the sun's direct light alone: a black room.
     Right before the title draws the sky into the view, Neo adds the light
     around (what the estimate gives the room itself) times each surface's
     own colour. `VICTORY_MIRROR_AMBIENT=<multiple>` scales it, `0` turns it
     off.
   The mirror now shows the character and the room behind him, about as
   bright as the room beside it; its light has no direction, so faces in it
   are flatter than on the console. Checked in that bathroom at 1920x1080 and
   at 2560x1440. The cell ran 38.8 frames a second in one run where the
   builds before ran 39.0 to 39.5, and 32.9 against 32.3 to 32.5 at
   2560x1440 with frame generation: no cost that stands out of the runs'
   own spread.
9. **2560x1440.** The interface is the right size there (menus and HUD were
   1.5 times too large): Remorc-e's
   [pull request 541](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/541)
   is carried. New in Neo, and experimental: the Series S profile with a
   2560x1440 picture (`--series-s --s-1440`), which is that console's
   lighter scene shown at the larger size.
10. **For the title's own rays** (`VICTORY_BVH_BUILDER=1`, still off):
    gtport646 found ([issue 3](https://github.com/KyleS98/VIctory-Neo/issues/3))
    that one program of 64-lane waves, which sums the shader bins' offsets,
    was run as two halves each summing alone; it now takes the exact form.
    CowboyBingus's
    [pull request 1161](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/1161)
    (`VICTORY_BVH_SIZE_COPY=1`) is carried. With both, the first house is no
    longer grey and blotchy with the rays on. And
    `VICTORY_BVH_WATCH=1` counts what the title asks its builder for (it
    asks in Direct3D 12's own structures: in the cell, per frame, about 50
    bottom-level structures, refits where read, and one top-level build of
    1,800 instances).
11. **Carried from open pull requests to that tree and measured here, with no
    gain on this PC** (39.5 against 39.4 in the cell; 32.3 against 32.5 at
    2560x1440): 1014 (Mikael Järvinen), 1038 (shreezzz), 394
    (BlackBookOfficial), 1094 (Ethan Anderson). Their authors measured gains
    on other cards and with less memory. 1093, by the same author as 1094,
    is not carried: together with Neo's own placement of threads it stalled
    the game here (28.6 frames a second with frames of seconds).

12. **A full card frees textures again while the PC is short of memory**
    (28 November, late;
    [issue 7](https://github.com/KyleS98/VIctory-Neo/issues/7), reported on
    an RX 6900 XT with 16 GB beside 32 GB of RAM). Idle textures leave the
    card by two rules: the card's own, as it nears its limit, and one for
    the PC's memory, which takes only textures whose title memory is no
    longer mapped. Since pull request 394 was carried, the PC's rule was the
    only one asked while the PC's memory was tight (under 8 GB of commit
    left, or under a quarter of RAM): a card at its limit let nothing else
    go, new textures waited ("no room, new textures wait" for 12 of that
    session's 21 minutes), and walls stayed black. Both rules are asked now
    (`VICTORY_SWEEP_BOTH=0`: as it was). Imitated here with the card's
    budget held to 11 GB (`VICTORY_VRAM_BUDGET_MB`) and the PC's room to
    3.7 GB (`VICTORY_HOST_ROOM_MB`, new, a test): no room in 22 of 53
    samples and 9,500 textures waiting before; room in all 53 and 700
    waiting after, with the cell's wall textures back.

13. **Upstream's main of 29 November is in** (`f9dfb76f`, 388 commits past
    the base before: faces that showed only eyes and teeth, the trees' culling
    on NVIDIA cards, the title's own temporal pass as an option, a
    mouse-and-keyboard bindings file, and much more; that tree's README has
    them). Where Neo goes another way than that tree:
    - **No compute program of the title is refused on an NVIDIA card.**
      Upstream's main refuses 38 of them there since two stricter rules in
      its translator (its pull request 43, a proof for writes to a wave's
      shared memory, and a rule that keeps a skip around any loop): the
      reflections' ray prepass, the temporal resolves, the particles'
      updates, the shadows' classification. Merged as it was, rooms and
      title cards came out white here, and with the worst of it mended the
      sun still did not reach characters (the cell's window: no light on
      the hair and the shoulder). Neo takes both rules back out and carries
      aventureroestelar-source's open
      [pull request 1504](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/1504)
      (the shader part: wave64 programs folded exactly onto 32-lane cards),
      with which 17 of those programs have an exact form where they had an
      approximate one. A full preload leaves no shader untranslated (6
      before the merge).
    - **Neo's own placement of threads stays, upstream's is off**
      (`VICTORY_CACHE_CORES=0`, `VICTORY_SUBMIT_CORE=0`). Together they
      stalled on a Ryzen 9 9950X3D: 31.9 frames a second with frames of up
      to 2.2 s, and upstream's alone 8.1, where Neo's alone ran 34.9.
    - The fix of item 12 is in this tree's shape (its sweep also has a
      flush on F7 and F8).
    - Of the pull requests of items 10 and 11, 394 and 1161 are upstream's
      own now, and 1094, closed there, is no longer carried; 1014 and 1038
      still are.
    - Upstream leaves the reflections' miss program out for opaque and
      transparent surfaces; Vader runs it again, with the stand-in after it
      (left out, reflective surfaces indoors showed red and green garbage).
      `VICTORY_RAYMISS_KEEP=0` leaves it out; Neo measured 32.2 and 33.1
      frames a second with it in the cell where it ran 33.5 without.
    The prologue's cell at 2560x1440 with frame generation: 33.5 frames a
    second in two runs (33.0 and 33.1 before), frames of 29.4 ms at the
    median and 41.5 at the 99th percentile (30.0 and 44 to 45). Over the
    opening and the cell its frames match the build before's as closely as
    two runs of that build match each other.

14. **For cards of 8 GB: carried, and what was measured** (29 November).
    RomanFama592's open
    [pull request 1944](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/1944)
    to that tree is in: past its budget the card takes no first upload of a
    texture whose size is not known (each was weighed as one byte and always
    fitted) nor one that only fills again what eviction just freed, and
    render targets, depth and what shaders write are given a high residency
    priority, so that Windows pages textures before them. Its author
    measured 3 to 5 frames a second before and 14.9 after on an RTX 4060 Ti
    8 GB. Here, on a 24 GB card held to a 7,062 MB budget
    (`VICTORY_VRAM_BUDGET_MB`; nothing is paged, so only what the layer
    puts on the card shows), it refused 9,045 such uploads in four minutes
    where none had been, and changed no frame rate at the play settings
    (33.1 against 33.2). It does not bring the card under that budget by
    itself: 7,192 MB in use, 1,589 MB of it free inside texture blocks.
    `VICTORY_TEXTURE_POOL=0` does (5,578 MB; 38.4 frames a second against
    37.8 with the blocks, on the Series S profile at 1280x720). That switch
    is not a default yet: it waits for a report from a card of 8 GB
    ([issue 10](https://github.com/KyleS98/VIctory-Neo/issues/10)).

15. **Keyboard and mouse for real** (29 November). The mouse aims the
    camera directly (`VICTORY_NATIVE_MOUSE=1`: MaroonCoffee's native aiming,
    after lyufeng000, taken from that tree and made opt-in here, with Neo's
    key layout kept and its keys moved off Neo's own), and the game's
    prompts show the keys that layout really uses (MMaddoux's key prompts
    and Xiaobonor's choice of prompt art, adapted to `VICTORY_PAD_KEYS`, the
    native mouse and the driver's seat). Played by hand; the README's
    keyboard and mouse section has the switches.
16. **Indirect light at its full strength, and three pull requests of
    Melow-code's** (29 November).
    - The title fills its environment BRDF table once, with three loops of
      1,024 samples a pixel; a pixel program's loops are cut at 128
      iterations here (larger caps once lost the card), so the table was
      never written and everything lit indirectly came out at half to two
      thirds. For those three programs the cap is 4,096
      (`VICTORY_LONG_LOOPS`). Found and measured by gtport646
      ([issue 3](https://github.com/KyleS98/VIctory-Neo/issues/3)). Here:
      the cell's right wall 25.5 to 35.4 of 255 and its sheets of paper
      26.0 to 37.0 (two runs each way, agreeing within 0.5), the bathroom
      of the first house from 79 to 97 over the picture; no frame rate
      changed (36.0 and 35.4 against 35.8 and 36.2 without frame
      generation; Series S 38.5 against 38.9).
    - [12](https://github.com/KyleS98/VIctory-Neo/pull/12): the carry of
      `s_lshl<n>_add_u32`. [13](https://github.com/KyleS98/VIctory-Neo/pull/13):
      BC7 dictionary indices in BCPack, as upstream has them.
      [14](https://github.com/KyleS98/VIctory-Neo/pull/14): the wave64 fold
      takes its branches by the wave, with nine smaller faults mended: 223
      of the title's wave64 programs now fold exactly on a 32-lane card
      where 213 did, none is newly refused (2,677 of 2,682 compute programs
      translate, as before), and every one passes the DXIL validator.
    - Tested together under one preload: the cell twice, the Series S
      profile, the first house with its mirror, the deck. No error, nothing
      untranslated, no green, the wall's photo in every grab.

**What else was measured** for speed on 28 November, method by method, with
frame times: [docs/speed-methods.md](speed-methods.md). In short: on
this PC the frame is no longer the card's (half the pixels to draw changes
nothing) but the title's own main thread and the layer's thread that
prepares the card's work, and where the threads run is worth more than any
switch (nothing pinned: 34.8; as shipped: 39.4).

Tried on 28 November and left out, for no gain measured: asking the write
tracker about a submission's memory on a helper thread beside its start
(view memory and the kernel's part), reading the pages' last writes with no
lock, leaving out a barrier's wait where no shader ran since the one before
(67 of 694 a frame), `VICTORY_GUARD_HOT`, a core of its own for the
preparing thread, two frames in the line in place of one, more submissions
joined into one (it seemed to bring the dark patch more often: 3 runs of 5).

Also in the tree, off by default: `VICTORY_GUARDS_SPIN=<microseconds>`, a
shorter wait on the write tracker's lock. A profile had the thread that
prepares the card's work asleep behind that lock 2 ms of every 32 ms frame.
With the switch at 40 that thread's time fell by 2 ms in one pair of runs
and by nothing in another, and the frame rate did not move in either: the
graphics card is as close to its limit as that thread is. It is there for
whoever measures on a faster card.

Found with the tree's own tools: its frame line and timing run, its sampling
profiler, and A/B switches that flip while the game runs.
