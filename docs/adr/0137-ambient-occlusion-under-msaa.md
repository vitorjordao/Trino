# ADR 0137: ambient occlusion under MSAA reads a copy of the depth

Status: accepted (January 2027). Issue #310.

## Context

Under MSAA the occlusion (ADR 0014) read the multisampled depth target for every
sample of its kernel, for the normals and for the blur's weights. On an integrated
GPU that is most of what the effect costs: at 1080p the gather and the blur took
7.9 ms against 1.6 ms without MSAA (ADR 0090 › Measured), and the old street
(#361) spent 9.55 ms on its three passes at 4x against 3.76 at 1x.

## Decisions

### 1. One pass copies the depth once, at the picture's size

With MSAA a pass (`fs_depth`, GPU zone `ao depth`) writes an `R32Float` of the
picture's size: every pixel's first sample. The gather, the blur and the composite
read it as the depth. Only that pass reads the multisampled target.

Without MSAA nothing changes: no new pipeline, no new target. WebGL2 has no MSAA,
so its shaders are the ones they were.

The copy is 4 bytes a pixel (7.9 MB at 1920×1080, beside 63 MB of multisampled
color and depth in 64 bits). `SceneMemory::ao_depth` counts it. It is made with the
occlusion's targets, and goes with them when MSAA is switched or the passes are
released. castle64 on WebGPU draws 4x at 640×360, so its peak video memory grows
by 0.9 MB: the web test's ceiling went from 27.6 to 28.5 MB.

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
from 206 to 201 in the mask. MEASURE-HALF-COST

### 3. The first sample, not the nearest

The copy takes sample 0, which the occlusion read before, so the picture stays.
The nearest of the four was looked at on both copies. At half size it drew dashed
lines along thin geometry and washed the occlusion off the beam (69 999 pixels of
the street camera over 8/255). At full size: MEASURE-NEAREST

### 4. The composite reads the copy too

Above 540 lines the composite weighs four occlusion texels by how near their depth
is to the pixel's. That edge test needs the pixel's own depth, which the full copy
has. Measured both ways: MEASURE-APPLY

### 5. Open pixels are left alone

The composite and the blur first read the occlusion: where all of it is open (1),
the composite discards and the blur writes 1, without a depth read. The pictures
differ from before by at most 1/255, on edge pixels (where four ones weighted and
summed gave a hair under 1). The mask view has its own entry point and writes every
pixel.

### 6. The atmosphere and the shafts keep their own reads

MEASURE-ATMOS

### 7. A switch of MSAA forgets the old depth

`set_msaa` made the multisampled targets again but invalidated only the 8-bit
scene's passes: the post stack's occlusion and shadow-map composite kept a bind
group over the old depth. After 4x, 1x, 4x (a quality preset) the occlusion came
from the last frame drawn under MSAA before, or was missing if a frame without
occlusion came between. One function, `forget_msaa_depth`, now forgets every pass
that holds the depth, wherever the targets are made again
(`ambient_occlusion.rs::an_msaa_switch_leaves_no_stale_depth`).

## Measured

MEASURE-TABLE

## What is left of the three passes at 1x

MEASURE-1X
