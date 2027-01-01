# ADR 0137: ambient occlusion under MSAA reads a copy of the depth

Status: accepted (January 2027). Issue #310.

## Context

Under MSAA the occlusion (ADR 0014) read the multisampled depth target for every
sample of its kernel, for the normals and for the blur's weights. On an integrated
GPU that is most of what the effect costs: at 1080p the gather and the blur took
7.9 ms against 1.6 ms without MSAA (ADR 0090 › Measured), and the old street
(#361) spent 9.55 ms on its three passes at 4x against 3.76 at 1x.

## Decisions

### 1. One pass copies the depth once

With MSAA a pass (`fs_depth`, GPU zone `ao depth`) writes an `R32Float` target of
the occlusion's size (half the picture above 540 lines): each texel's depth is that
of its top-left pixel. The gather and the blur read it. A neighbor is then a
texel away, so the normal is rebuilt from depths two pixels apart at half
resolution, and a sample's hit reads the texel its point falls in. At the picture's
border the neighbor on the other side stands in.

Without MSAA nothing changes: no new pipeline, no new target.

### 2. The first sample, not the nearest

The copy takes sample 0, which the occlusion read before.

MEASURE

### 3. The composite keeps the depth target

At half resolution the composite weighs four occlusion texels by how near their
depth is to the pixel's. The pixel's depth still comes from the multisampled
target (sample 0); the four texels' from the copy.

MEASURE

### 4. Open pixels are left alone

The composite and the blur first read the occlusion: where all of it is open (1),
the composite discards and the blur writes 1, without a depth read. The picture is
the same; the blend's read and write of a 64-bit color go with it. The mask view
has its own entry point and writes every pixel.

### 5. The atmosphere and the shafts keep their own reads

MEASURE

### 6. A switch of MSAA forgets the old depth

`set_msaa` made the multisampled targets again but invalidated only the 8-bit
scene's passes: the post stack's occlusion and shadow-map composite kept a bind
group over the old depth. After 4x, 1x, 4x (a quality preset) the occlusion came
from the last frame drawn under MSAA before. One function now forgets every pass
that holds the depth, called wherever the targets are made again
(`ambient_occlusion.rs::an_msaa_switch_leaves_no_stale_depth`).

## Measured

MEASURE

## What is left of the three passes at 1x

MEASURE
