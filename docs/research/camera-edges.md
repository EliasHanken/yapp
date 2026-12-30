# Clean edges for camera effects, 2026-12-23

The outline of a person over a blurred room or a picture had teeth, a soft halo round it,
and a strip of sharp room behind someone who moved. Three causes, three fixes, all in
`crates/media-livekit/src/camera/effects/`; no new crate, no new model, nothing added to
the app but code. The spike before it (`camera-effects.md`, on its own branch) left this
open: "edges not good enough (add the bilateral filter, then try PP-HumanSeg)".

## What was wrong

1. **Teeth.** The mask is 256×144, so one of its pixels is five of the frame's at 720p,
   and it was only scaled up. Nothing looked at where the picture itself has an edge.
2. **The halo** was the person: the room was blurred with them still in it, so their hair
   and skin spread into the wall beside them.
3. **The strip.** Masks are made ten times a second and used for one to four frames. At a
   normal sway the head is 5 to 20 pixels further by then.

## What it does now

| Step | How | Where |
|---|---|---|
| The mask goes along with the person | Blocks near the edge are looked for in the frame the mask was made of, by their detail and how they differ from the whole picture, not their brightness; the mask is moved by as much. Where a block isn't found again, its neighbours' movement counts | `carry.rs` |
| Steady when still, quick when not | The newest mask is mixed in by 25% a frame where it hardly differs, up to 62% where it does | `carry.rs` |
| The edge follows the picture | A guided filter on light and both colours, at a quarter of the frame's size, its fits scaled up and applied to the frame's own pixels | `matte.rs` |
| When in doubt, room | The soft edge's middle moved from 128 to 140 of 255; blocks without an edge near them are never fitted, so nothing in the room can show through | `matte.rs` |
| No halo | Each pixel weighs in the blur by how much of it is room | `blur.rs` |

## How it's measured

`measure_camera_edges` (an ignored test in `effects/edge_check/`) draws people whose
outline is known exactly, with hair, loose strands, headphones and a raised hand, in a
dim room, a light one with books and a window, and one as bright as they are; still,
swaying (170 pixels a second) and leaning over (900). The real model makes the masks: it
takes these drawings for people. 34 frames a scene count, with a sensor's noise.

- **off**: how far the edge is from the true one, in pixels.
- **jagged**: how far each place of it is from the average of its neighbours.
- **shown**: room let through sharp, as the width of a strip along the outline.
- **lost**: person taken away, likewise.
- **halo**: levels (of 255) the blurred room is off, 4 to 40 pixels outside.
- **fringe**: levels of colour the edge is off, over a picture.
- **flicker**: levels the edge changes from frame to frame without cause.

## Numbers

Before / after, `mac-m5pro`, release, the same frames and masks for both. **These are the
best case**: each mask is there one frame after the one it was made of, which takes a mask
in under 33 ms.

| Scene | off | jagged | shown | lost | halo | fringe | flicker |
|---|---|---|---|---|---|---|---|
| dim, still | 5.9 / **1.6** | 2.5 / **1.7** | 1.32 / **0.02** | 0.15 / 0.18 | 7.7 / **1.1** | 4.2 / **1.7** | 0.7 / 1.5 |
| light, still | 10.8 / **7.9** | 1.8 / **0.7** | 0.54 / **0.12** | 4.3 / 4.2 | 22.2 / **2.7** | 6.1 / **4.9** | 0.3 / 0.4 |
| alike, still | 6.5 / **0.9** | 2.9 / **0.8** | 1.18 / **0.36** | 0.27 / 0.03 | 5.4 / **1.2** | 4.4 / **2.0** | 0.5 / 0.9 |
| dim, swaying | 8.8 / **1.4** | 2.2 / **1.3** | 3.31 / **0.05** | 1.57 / 0.13 | 7.0 / **1.1** | 8.0 / **1.7** | 23.5 / **5.7** |
| light, swaying | 12.2 / **7.2** | 2.5 / **0.9** | 2.21 / **0.30** | 3.7 / 2.8 | 21.3 / **2.5** | 9.4 / **5.0** | 25.4 / **9.6** |
| light, leaning | 17.1 / **1.0** | 2.3 / **0.7** | 11.85 / **0.27** | 11.0 / 0.03 | 23.3 / **2.3** | 10.8 / **1.7** | 74.0 / **5.7** |

### A mask that takes longer

On a busy or slower computer a mask takes 40 to 100 ms and is two or three frames late.
Still pictures hardly change with it (0.01 in any column after, 0.05 before). For those who
move, before / after:

| Scene | Frames late | off | shown | lost | halo | flicker |
|---|---|---|---|---|---|---|
| dim, swaying | 1 | 8.8 / **1.4** | 3.31 / **0.05** | 1.57 / 0.13 | 7.0 / **1.1** | 23.5 / **5.7** |
| | 2 | 10.8 / **1.5** | 4.37 / **0.05** | 2.58 / 0.14 | 6.8 / **1.1** | 24.2 / **5.7** |
| | 3 | 12.8 / **1.4** | 5.43 / **0.06** | 3.60 / 0.13 | 6.6 / **1.1** | 24.2 / **5.7** |
| light, swaying | 1 | 12.2 / **7.2** | 2.21 / **0.30** | 3.73 / 2.81 | 21.3 / **2.5** | 25.4 / **9.6** |
| | 2 | 13.8 / **7.2** | 3.02 / **0.31** | 4.56 / 2.78 | 20.8 / **2.5** | 25.7 / **9.7** |
| | 3 | 15.3 / **7.2** | 3.81 / **0.29** | 5.39 / 2.85 | 20.4 / **2.6** | 25.4 / **9.7** |
| light, leaning | 1 | 17.1 / **1.0** | 11.85 / **0.27** | 10.95 / 0.03 | 23.3 / **2.3** | 74.0 / **5.7** |
| | 2 | 19.2 / **1.0** | 16.71 / **0.25** | 15.77 / 0.03 | 22.4 / **2.3** | 72.2 / **5.7** |
| | 3 | 20.4 / **1.2** | 21.31 / **0.27** | 20.34 / 0.27 | 21.9 / **2.4** | 72.8 / **7.7** |

The first version of the carrying expected one frame of movement whatever a mask took.
Leaning over, that was off by 1.6, 3.1 and 9.1 pixels at one, two and three frames, and
showed 0.6, 1.5 and 8.6 of the room. Three things changed:
- The movement expected is what was seen since the mask's frame, however many frames.
- A block that isn't found again takes its neighbours' movement instead of none. That is
  the wall behind someone who has just moved off it.
- A block is also known by how light it is against the whole picture, so a plain jumper
  isn't taken for a plain wall.

Read with care:
- In "light" most of what's off is the raised hand, which the model doesn't see. No
  filter can give back what the mask never had.
- Flicker rises a little in still pictures (about one level of 255): the edge now follows
  the frame's own pixels, and their noise with them.
- How alike a block must be to count as found was chosen on these same scenes (2, 4, 6, 8, 12
  and 16 levels a pixel were tried, and no limit; 8 to 16 hardly differ, 12 is used). Other
  pictures may do less well.

### Step by step

The first prototype, one step after another, masks one frame late (off / shown / halo):

| Scene | before | guided by light | and by colour | blur weighed | mask carried |
|---|---|---|---|---|---|
| dim, still | 5.9 / 1.3 / 7.7 | 2.9 / 0.4 / 7.7 | 3.0 / 0.1 / – | – / – / 1.1 | the same |
| alike, still | 6.5 / 1.2 / 5.3 | 5.9 / 1.1 / 5.3 | 2.0 / 0.4 / – | – / – / 1.2 | the same |
| dim, swaying | 8.8 / 3.3 / 7.1 | 4.2 / 1.8 / 7.3 | 3.9 / 1.4 / – | – / – / 1.1 | 2.5 / 0.3 / 1.1 |
| light, leaning | 17.1 / 11.9 / 23.3 | 15.1 / 11.8 / 23.4 | 15.1 / 11.8 / – | – / – / 10.9 | 3.2 / 1.4 / 3.4 |

Then the size of the filter's window, on "alike, still" (off / jagged): 4 small pixels
3.6 / 2.0, 6 1.7 / 1.4, **8** 0.8 / 0.7, 11 0.75 / 0.7 with more flicker and more room
shown. The noise it ignores (6, 12 or 25 levels²) hardly matters; 12 is the middle.

A joint bilateral filter, the plan's fallback, wasn't built: it looks at each of the
frame's 920,000 pixels' neighbours, where the guided filter's cost doesn't grow with its
window. Cleaning the edge pixels' own colour wasn't needed after the edge moved inwards.

## Time

One 720p frame with strong blur and a person in it, one thread, release, on `mac-m5pro`.
Before and after took turns on the same frames, at a calmer moment:

| | before | after | the plan's target |
|---|---|---|---|
| still, median (p99) | 2.0 ms (2.4) | 3.0 ms (3.6) | ≤ 4 ms |
| leaning over, median (p99) | 2.0 ms (2.4) | 3.7 ms (4.2) | ≤ 4 ms |

**With other builds running it's over the target:** the six scenes one by one took 4.7 to
6.2 ms (load average about 19). Through the real stage in that same run, with generated
frames that have no person in them (`bench_camera_effects`): strong blur 4.1 ms, light 4.2,
a picture 2.1, and a mask 25 ms (one in a hundred 64). The whole effect at 30 frames and
10 masks a second took 23% of a core; the plan allows 35%.

**Ordinary PCs.** GitHub's machines stand in for them (four threads each, 2026-12-24,
`measure_camera_cost`: someone leaning over, masks made beside it). Both had an AMD EPYC 9V74.
Median and 95th percentile of a 720p frame in ms, each look alone in a process of its own, as
the edges were first built and after the next paragraph's changes:

| | light blur | strong blur | a picture |
|---|---|---|---|
| Windows, before | 8.3 (8.7) | 8.3 (8.8) | 5.2 (5.7) |
| Windows, after | 5.8 (6.2) | 5.9 (6.3) | 4.2 (4.6) |
| Linux, before | 15.8 (16.5) | 15.8 (16.5) | 9.1 (9.8) |
| Linux, after | 9.4 (10.1) | 9.5 (10.2) | 6.3 (6.9) |

At 640×360 it's 1.3 to 2.7 ms on both, before and after, and a mask takes 23 to 26 ms. An
earlier run on Windows with an Intel Xeon 6973P took 8.5 to 9.1 ms for a blurred frame and 6
for a picture, before.

**What made it cheaper**, for every look: rounding without a cast, which x86 processors did
one value at a time; fits averaged only near an edge; the room scaled up in fixed steps
instead of by a table; movement worked out by row, not by pixel. To the eye the pictures are
the same: at most 0.15% of their values differ, by one level of 255. On this Mac blurred
frames take 10 to 23% less and a picture 4 to 15%.

**On that Linux machine the first look in a process was slow, and why isn't known.** Whichever
look came first at 720p took 1.6 to 1.9 times as long as when it followed another in the same
process: strong blur 9.5 ms first and 5.7 later. Nearly every part of the frame was slower, and
it lasted for all of the look's frames. Windows and 640×360 showed none of it. The same day's
next run got a Linux machine with an Intel Xeon 6975P-C, and there a look alone took no longer
than one that followed another:

| Linux, Intel Xeon 6975P-C | light blur | strong blur | a picture |
|---|---|---|---|
| before | 8.8 (9.6) | 8.0 (8.6) | 5.5 (6.5) |
| after | 5.9 (6.6) | 6.2 (7.5) | 4.4 (5.5) |

So it goes with the machine, not with every Linux. Two guesses are ruled out:

- The blur's two buffers starting at the same place in their memory pages: the blur's passes
  alone take the same 1.8 ms however far apart the two lie, and whatever the radius.
- Buffers made anew for each frame: the compositor makes all of its own once per frame size.
  Once warm it had no page fault at all, on this Mac and on the Intel Linux machine.

A third, that the first look's memory lies badly, wasn't tested: nothing was slow in the run
meant to show it, and the system gave out no huge pages. The slow case is the one to plan for:
in the app the effect is likely to come first.

The ladder now watches this too. When more than one frame in ten over three seconds takes
longer than 16 ms, half the time until the next one, the picture goes to 640×360, where a
frame takes a third as long. It comes back after a pause of 30 s, doubling to five minutes,
once those smaller frames are quick enough to say the full size would do; a computer that's
always too slow stays there. The limit isn't the plan's 8 ms: that's for the median, and it
would have sent the smaller picture for blur on every machine above, as first built. As it is
now, 0.3% of frames at most take longer than 16 ms there.

## Masks as often as they're meant to come, 2026-12-30

Ten masks a second were asked for and about 8.3 came. The next one was due 100 ms after the
last one *went*, and a frame that came a hair before that waited for the one after it: a third
of the masks were a frame late. At 7.5 a second nearly all of them were. Now the next one is
counted from when the last was *due*, and a frame up to half a frame early will do.

**That fault also made a very slow computer give up.** Where a mask takes about 125 ms, the
last frame before the next one uses a mask 233 ms old, just inside the limit of 250. A few
late ones in a busy moment made the ladder ask less often, 7.5 a second; the fault turned
that into every fifth frame instead of every fourth, so one frame in five had a mask 266 ms
old, which is late again, down to the last step and a fully blurred picture. It was there
before the edges were: of three runs each in turns, `main` gave up in one, and this in none
(nor in three more).

Late masks also cost the sharp picture for the rest of a call: only slow frames ever went back
to the full size. Now both do, after the same pause.

Strong blur at 720p on `mac-m5pro`, release, three runs of 300 frames each in turns with
`main`, other builds running (load 5 to 9):

| | `main` | now |
|---|---|---|
| Masks a second | 8.3 to 8.4 | **10.0** |
| Age of the mask on a frame, middle (95th percentile) | 67 to 70 ms (133) | 66 to 67 ms (**103 to 105**) |
| A frame | 2.2 to 2.8 ms | 3.4 to 3.8 ms |
| The whole effect | 21 to 26% of a core | 27 to 32% of a core |

The last two rows are the price, for the edges and for a fifth more masks. It's inside the
plan's 35%.

**What a very slow computer shows.** Masks of about 130 ms are there four frames after the one
they're made of, and the next is asked for only then (`edge_check` with a mask every fourth frame):
swaying looks as good as on a fast one (off by 1.5 pixels in the dim room, 0.06 of the room shown).
Leaning over quickly, the edge is off by 2.3 and a strip of 0.9 pixels of the room shows (12 in the
worst frame); on a fast computer that's 1.0 and 0.2 (0.9). Masks slower than about 130 ms are past
the 250 ms: the picture is fully blurred, as before. At 165 ms a mask the strip would be 3.9 pixels,
so letting older masks count would need the founder's word.

**An unoptimised build** takes 365 ms over a 720p frame with strong blur and 170 ms over a
fully blurred one, so it always sends the smaller picture, at a few frames a second. Judge
the effect in a release build.

## When the room moves too, 2026-12-30

A review found what the scenes above leave out: a laptop carried about, a phone in the hand, a
train. The person stays and the whole room moves past. A block at the outline often holds more
room than person, so its best match was where the *room* went, and the outline went along: a
strip of room showed on one side, and hair was cut off on the other. The faster the room and
the more there is on the wall, the worse; from some speed on it was worse than not carrying the
mask at all.

Now a block is judged in two parts. The pixels the mask calls person are compared where they
were with where they'd be now. The room round them is compared with the room as a whole, whose
movement is worked out first from the blocks with no person in them. Where the room comes out
from behind the person nobody knows what's there; such a pixel counts for little, and for
nothing if it looks like what was beside them. If the person's pixels say they stayed, they
stayed, however the room moved.

`edge_check` has these scenes now: the room at up to 150, 360 and 720 pixels a second
(nudged, carried, swung), the person still or swaying, before a light wall with a window and a
shelf, a plain one, one papered with shapes that are all different and one tiled with the same
shape over and over. A mask is there one to four frames late. The
room shown sharp beside the person, in pixels round the outline: mean, and in the worst frame.

| Scene, one frame late | `main` | carried by whole blocks | in two parts |
|---|---|---|---|
| light, carried | 0.55 (0.9) | 0.07 (1.0) | **0.08 (0.4)** |
| papered, nudged | 1.2 (2.4) | 0.6 (1.8) | **0.2 (0.4)** |
| papered, carried | 1.4 (2.1) | 1.3 (4.2) | **0.2 (0.4)** |
| papered, swung | 1.5 (2.2) | 2.2 (7.1) | **0.2 (0.5)** |
| tiled, swung | 1.2 (1.6) | 0.5 (6.2) | **0.1 (0.2)** |
| papered, carried, the person swaying | 3.1 (6.9) | 0.8 (2.6) | **0.2 (0.4)** |
| papered, the person leaning over | 12 (27) | 1.2 (6.4) | **0.2 (0.5)** |
| light, the person leaning over | 12 (28) | 0.3 (1.1) | **0.2 (0.9)** |

| The same, four frames late | `main` | carried by whole blocks | in two parts |
|---|---|---|---|
| papered, carried | 1.3 (2.1) | 2.5 (6.4) | **0.2 (0.3)** |
| papered, swung | 1.7 (2.1) | 2.4 (15) | **0.2 (0.7)** |
| papered, the person leaning over | 28 (52) | 3.5 (36) | **0.3 (1.3)** |
| light, the person leaning over | 28 (52) | 1.6 (9.3) | 0.9 (12) |
| plain, the person leaning over | 28 (52) | 0.2 (3.4) | 0.7 (12) |

None of these 20 scenes shows more of the room than `main` at any of the four, in the mean or in
the worst frame, or has its edge further off. A review's own scenes agreed in the mean; in one
worst frame it was 16.0 against 14.9 (a shaking phone, papered, four late). Against carrying by whole blocks the worst frame
is worse in the last two rows; elsewhere by a fifth of a pixel at most. The edge flickers up to
one level of 255 more than on `main` where hardly anything moves, as before this change.

It takes up to about 0.7 ms of a frame when someone or the room moves, and 0.1 when nothing
does, measured with other builds running.

**With masks four frames late, parts of the person are blurred away for a few frames.** Leaning
over, 3 to 6 frames of 34 lose more than 8 pixels of them (`main` 30). With a shaking phone or
sudden jumps 9 to 14 of 28 do, more than on `main` (2 to 7).

**The scenes are drawn.** Nobody has measured a real camera carried about: its picture is
smeared by the movement, turns and changes size, and none of that is in here.

**After three tries in a row, the full size isn't tried again.** Where masks are late only at
the full size, going back to it cost a few fully blurred seconds every five minutes, for ever.
After three in a row it stays at the smaller step until an effect is chosen anew.

## Vision on macOS, looked into on 2026-12-23

*Built since, below.*

`VNGeneratePersonSegmentationRequest` comes with macOS 12 and later. Measured from a small
Swift program on this Mac, on 1280×720 NV12 frames, one at a time, while other builds ran:

| Level | Mask | Median time | CPU time |
|---|---|---|---|
| fast | 256×192 | 5–6 ms | 4–5 ms |
| balanced | 512×384 | 17–19 ms | 11–12 ms |
| accurate | 2016×1512 | 50–63 ms | 19–20 ms |
| ours, for comparison | 256×144 | 18–21 ms | the same |

- **Quality isn't known.** Vision doesn't take the drawn people for people: its masks of
  them are empty. Judging it takes pictures of real people, which nobody has given for this.
- **What it would take:** no `objc2-vision` in the lock, so a new crate, or about 150 lines
  by hand on the `objc2` and `objc2-core-video` we have, behind the `Segmenter` trait, which
  would have to take a pixel buffer as well as the model's small input.
- **What it could bring:** masks for every frame at about the CPU cost of ours for ten a
  second. That's less lag than carrying can give, not a finer edge: "fast" is as coarse as
  ours, and the filter would still be needed.
- **Recommendation:** not now. One way on every OS is worth more while the edge is no
  longer the mask's. Look again if batteries or fast movement come up on real Macs.

## Apple's outline on a Mac, 2026-12-30

The founder tried both with a real camera: Apple's was best sitting still, with a raised
hand, leaning over, in a dark room and with a picture behind (#978). So on macOS 12 and later
Vision finds the person, at its middle level (512×384), for every picture. The rest is the
same code for everyone: the small picture, the fit to its edges, the blur. Our model stays
for macOS 11, Windows, Linux, and for when Apple's is late or fails.

### Why it took 25 ms in the trial and 12 before

Each way took its turn, 30 pictures at a time, so other work fell on all alike (`mac-m5pro`,
other builds running, load 13 to 17):

| What was tried | Middle (95th percentile) | |
|---|---|---|
| 1280×720, video range | 15.7 ms (28) | the trial |
| 1280×720, full range | 16.2 (24) | |
| 512×384, BGRA or NV12 | 15.3 to 15.4 (25) | no gain in making it smaller first |
| Without pauses between pictures | 15.1 (24) | so it isn't falling asleep |
| A new request each time | the same | |
| Its fast level | 5.5 (10) | as coarse as ours |

So neither the size, the format, nor a copy. **It is what else runs.** Of about 9 ms in
Vision a third is the chip for AI, a quarter the graphics chip through Core Image, the rest
the processor; it goes back and forth between them and waits for each. Every wait grows when
others want the same: builds, and in the trial two more effects and three moving pictures.
Two that ask Vision at once take about twice as long each. The first outline in a process takes
0.2 to 0.8 s, later ones don't.

One thing helped: the thread that asks says that somebody is waiting for it (the class
"user initiated"). In one run 2 of 100 outlines then took over 22 ms, and 15 of 100 at the
ordinary class; in a busier run it was 35 and 46.

### Beside the pictures

A picture waits for its own outline, 20 ms at the longest (`finder.rs`). One that doesn't come
in time goes with the one before, moved along with the person as above. So lateness never adds
up, and no picture is left out for it. When more than half miss their picture, none waits any
more; outlines go on being made as fast as they come. Later than 100 ms too often, or none for
250 ms, or an error: our model takes over. It goes back by itself after 30 s to five minutes,
once four outlines made on the side were quick, while ours goes on; the first of each round
doesn't count, as Vision sets itself up in it.

Someone leaning over at 30 pictures a second, 20 s each, through the whole effect
(`measure_camera_finders`; load 15 to 21):

| | In the trial | Now, picture waits | Now, none waits | Our model |
|---|---|---|---|---|
| Delay added, middle | 25 to 27 ms | 18.9 ms | 3.7 ms | 4.5 to 5.7 ms |
| 95 of 100 under | 30 to 37 | 25 | 20 to 24 | 6 to 7 |
| Pictures with their own outline | all, 0 to 13 left out | 89 of 100 | hardly any | none |
| Outline behind the picture, middle (95th) | 0 | 0 (34 ms) | 34 to 37 (91 to 96) | 67 to 70 (102 to 126) |
| Processor, of one core | not measured | 37% | 37% | 35 to 41% |

The columns are different moments: which of the two middle ones it is depends on what else runs.
The 95th percentile of the third counts the seconds before it changed over.
In memory it's about 50 MB more than our model.

**What waiting is worth.** With the true outline of the drawn people standing in for Apple's,
at its size (`measure_camera_edges_with_an_outline_for_every_picture`), leaning over in the
light room, off / shown / lost:

| | |
|---|---|
| The picture's own outline | 0.74 / 0.09 / 0.00 |
| One picture late | 0.76 / 0.09 / 0.01 |
| Every second picture, two late | 0.81 / 0.12 / 0.02 |

One picture late was 1.01 / 0.15 / 0.51 at first: with a new mask for every frame the smoothed
one never learned how far the person had moved. With our masks, one in three
frames, it hardly mattered: 0.97 / 0.23 / 0.02 before and 0.94 / 0.20 / 0.06 now.

### Not on the graphics chip

Putting the picture together takes 3 to 5 ms on the processor. In Metal it was 1.2 ms in a test
program. It stays on the processor for now: it isn't what makes a picture late, it would be a
second way to draw the same look, to be kept alike, and the graphics chip is what a game wants.
It would take 3 ms off the delay and some of the processor's share, which is over the goal of
20% of a core: Vision alone needs about 10 ms of processor time a picture.

### Not known

- **How it looks on real people**, beyond one stock photo that Vision does find, moved over a
  drawn room: there it looked like the trial's. Vision doesn't take the drawn people for people.
- **Older and slower Macs, and Intel ones**, which lack the chip for AI. They were not measured;
  they are what the steps down are for.
- **With a game** filling the graphics chip.
- **Battery.**

## Not verified

- Real people and real cameras: motion blur, a camera's own sharpening and compression.
  The drawings have none of these.
- Windows and slower machines, for time.
- The smaller picture (640×360) by score; only that it works.
- The step to it on a computer that really is too slow; the test makes the time up.
