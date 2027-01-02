# ADR 0137: ambient occlusion under MSAA reads a copy of the depth

Status: accepted (January 2027). Issue #310.

## Context

Under MSAA the occlusion (ADR 0014) read the multisampled depth target for every
sample of its kernel, for the normals and for the blur's weights. On an integrated
GPU that is most of what the effect costs: at 1080p the gather and the blur took
7.9 ms against 1.6 ms without MSAA (ADR 0090 › Measured), and the old street
(#361) spent 9.55 ms on its three passes at 4x against 3.76 at 1x.

## Decisions

### 1. One pass copies the depth once, at its size

With MSAA a pass (`fs_depth`, GPU zone `ao depth`) writes an `R32Float` of the
depth's size (the picture's; under dynamic resolution the range's top): every
pixel's first sample. The gather, the blur and the composite
read it as the depth. Only that pass reads the multisampled target.

Without MSAA there is no copy: no new pipeline, no new target (decision 5 is the
one change there). WebGL2 has no MSAA.

The copy is 4 bytes a pixel: 8.3 MB at 1920×1080, beside the 99 MB of multisampled
color and depth of a 64-bit scene (66 MB of a 32-bit one). `SceneMemory::ao_depth` counts it. It is made with the
occlusion's targets, and goes with them when MSAA is switched or the passes are
released. castle64 on WebGPU draws 4x at 640×360, so its peak video memory grows
by 0.9 MB: the web test's ceiling went from 27.6 to 28.5 MB.

The copy and the two occlusion targets are sized by the depth, not by the frame,
so a step of dynamic resolution allocates nothing. Over a depth taller than 540
lines the occlusion targets are half of it, but never under 540 lines and the
width that goes with them: a step no taller than that computes the occlusion at
full resolution. A 1280×720 picture holds 0.6 MB more for it; 1920×1080 and up,
next to nothing.

The copy's pipeline is built with the first occlusion that reads it, or by the
occlusion's precompile job, and is one for the renderer. The post stack builds its
occlusion pass with or without occlusion, so a pipeline made with the pass would
be compiled for games that never turn the occlusion on.

### 2. Not at the occlusion's size

The issue asked for a copy at the occlusion's size (half the picture above 540
lines). It was built first and dropped for what it did to the picture: a sample's
hit reads the depth of its texel's top-left pixel, up to a pixel and a half from
where the sample points, and on a slanted or distant surface that is a false hit.
On the street at 1080p 4x (the street before its 32-bit color), pixels more than
8/255 from what the occlusion gave before, of 2.07 million:

| Copy | `street` game / mask | `inside` | `birdseye` |
|---|---|---|---|
| half size, first sample | 37 435 / 44 957 | 1 689 / 4 832 | 10 002 / 11 241 |
| half size, and a hit must lie above the point's plane | 31 493 / 44 468 | 1 689 / 4 832 | 8 222 / 10 014 |
| full size | 0 / 0 | 0 / 0 | 0 / 0 |

The half copy mottled the gable beam and the roofs, and darkened the far sky dome
from 206 to 201 in the mask. It saved little: its copy pass cost 1.13 to 1.40 ms and
the full one 1.15 to 1.51 ms (both in the slow group of Measured), so most of the copy is the
multisampled target's read, not the size written.

### 3. The first sample, not the nearest

The copy takes sample 0, which the occlusion read before, so the picture stays.
The nearest of the four was looked at on both copies. At half size it drew dashed
lines along thin geometry and washed the occlusion off a beam (69 999 pixels of the
street camera over 8/255). `ambient_occlusion.rs::the_depth_copy_takes_the_first_sample`
holds the choice (an edge that covers three samples of a row and not the first).
At full size it differs from sample 0 mostly on roof
edges and grazing roof tiles (32 276, 5 652 and 2 922 pixels of the three cameras
over 8/255), with neither looking better. The mask of sample 0 is nearer the
single-sampled one (30 514, 6 123 and 1 215 pixels over 8/255 against 37 110, 9 145
and 1 836), and the nearest of four makes the copy 0.4 to 0.6 ms dearer.

### 4. The composite reads the copy too

Above 540 lines the composite weighs four occlusion texels by how near their depth
is to the pixel's. That edge test needs the pixel's own depth, which the full copy
has. Measured both ways in the slow group: with the pixel's depth read from the
multisampled target (the half-size build) the composite cost 1.5 to 1.8 ms, from the
copy 0.9 to 1.0 ms.

### 5. Open pixels are left alone

The composite and the blur first read the occlusion: where all of it is open (1),
the composite discards and the blur writes 1, without a depth read. The mask view
has its own entry point and writes every pixel.

Up to 540 lines the pictures are the same bytes. Above, about 5 % of a street
frame's pixels differ, by at most 3/255 (the 32-bit scene color), with MSAA and
without: 94 to 99 % of them are now exactly the frame without occlusion. The old
upsample weighted four ones into a hair under 1, and the blend rounded open pixels
down by one step of the float color.

### 6. The atmosphere and the shafts keep their own reads

The atmosphere reads the multisampled depth too, but once or twice a pixel, not
once a sample of a kernel. Its pass costs 1.51 ms at 4x against 0.96 at 1x (the
linear-light bench, 64-bit color).

Sharing the copy was tried as a throwaway build: the atmosphere and the shafts read
the `R32Float` through their float-depth shader. Runs alternated, at the same
speed (the gather took 2.8 ms in both): the atmosphere's pass went from 2.2 to
1.65 ms with 64-bit color and from 1.96 to 1.64 ms with 32-bit color.

Not done. It would take a third variant of the atmosphere's pass (its pipelines,
their precompile jobs, and the multisampled path kept for a frame without
occlusion) to save 0.3 to 0.6 ms, only in a scene that has both
effects under MSAA. It is in `docs/BACKLOG.md`.

### 7. A switch of MSAA forgets the old depth

`set_msaa` made the multisampled targets again but invalidated only the 8-bit
scene's passes: the post stack's occlusion and shadow-map composite kept a bind
group over the old depth. After 4x, 1x, 4x (a quality preset) the occlusion came
from the last frame drawn under MSAA before, or was missing if a frame without
occlusion came between. One function, `forget_msaa_depth`, now forgets every pass
that holds the depth, wherever the targets are made again
(`ambient_occlusion.rs::an_msaa_switch_leaves_no_stale_depth`).

## Measured

The old street (#361, its scene and assets of `env/street` at 4a17b0f5: 32-bit
scene color, grain) at 1920×1080 on High, on a Radeon Vega (RADV Renoir, an
integrated GPU). GPU zone medians, the three occlusion passes together with the
copy. The runs alternated before and after. A discrete GPU was not available.

The harness reads `freq1_input` after each submit. The runs of this first session
fell into two groups about twice apart, which the reading followed (1.6 to 1.9 GHz,
and 200 to 600 MHz while other builds shared the APU's power budget), so the rows
are split by it. A later quiet run gave the same times under both readings: the
sample is not the clock a pass ran at, so read the two tables as a fast and a slow
group.

The fast group (read 1.6 to 1.9 GHz; 1 to 3 runs each):

| Camera | 4x before | 4x after | 1x before | 1x after |
|---|---|---|---|---|
| `street` | 8.78 ms | 3.71 ms | 3.06 ms | 2.71 ms |
| `inside` | 7.14 ms | 3.50 ms | no run in this group | 2.75 ms |
| `birdseye` | 8.11 ms | 3.47 ms | 3.01 ms | 2.41 ms |

The slow group (read 400 MHz in the median; 7 to 10 runs each):

| Camera | 4x before | 4x after | 1x before | 1x after |
|---|---|---|---|---|
| `street` | 13.78 ms | 5.82 ms | 7.20 ms | 5.36 ms |
| `inside` | 13.38 ms | 5.90 ms | 6.72 ms | 7.74 ms |
| `birdseye` | 12.60 ms | 5.21 ms | 5.59 ms | 4.99 ms |

The slow 1x runs spread by 2 ms and more, and `inside` came out higher after (6.72
against 7.74 ms). That camera was run again at 1x, before and after alternated five
times over with every other build paused (10 runs each): the gather 1.19 against
1.17 ms in the median, the three passes 2.97 against 2.56 ms, and no pair had the
new build slower. The gather's shader is the same in both, so the earlier figure
was noise.

By zone, `street` at 4x in the fast group: gather 3.45 → 0.96, blur 3.26 → 0.49,
composite 2.06 → 0.81, and the copy 1.44 ms. The whole GPU frame at 4x went 26.0 →
20.6 (`street`), 19.4 → 15.7 (`inside`) and 25.9 → 21.7 ms (`birdseye`).

The linear-light bench (`linear_frame.rs`, one cloth and open sky, 1080p) at 4x:
7.59 → 2.48 ms; at 1x: 2.53 → 1.49 ms, the blur and the composite skipping its open
pixels. These are one run each, all of before and then all of after, with no clock
recorded.

A 1x frame builds the same pipelines as before (`pipes=` 26 on the street, before
and after), and so does a frame without occlusion under MSAA. An MSAA frame with
occlusion builds one more, the copy's (43 → 44).

## What is left of the three passes at 1x

In the fast group, the `street` / `inside` / `birdseye` cameras, and the pixels more
than 8/255 from the same frame without the change (game view, the street before its
32-bit color):

| Change at 1x | Saves | Pixels moved |
|---|---|---|
| a 3-tap blur (now 5) | 0.19 / 0.20 / 0.10 ms | 9 402 / 1 520 / 4 650 |
| the composite takes the nearest texel, no depth test | 0.39 / 0.36 / not measured ms | 6 076 / 5 721 / 3 875 |
| 8 samples a pixel (`AoQuality::Low`, already a setting) | 0.59 / 0.77 / 0.40 ms | 2 651 / 3 629 / 274 |

These are one or two runs each. One `street` run of the third row that fell in
neither group (read 1.0 GHz) is left out.

None gives more than 1 ms, so none is done. A composite at half size can't exist: it
multiplies the frame, so only its upsample can be cheaper (the second row).
