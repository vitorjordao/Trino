# ADR 0113: pipelines at first use, and a Web warm-up that waits

Status: accepted (December 2026, GitHub #417). Amends ADR 0031 (§3, the warm-up). Implemented in
`trino-render-wgpu` (`renderer/family.rs`, `renderer/precompile.rs`) and `trino-platform-web`.

## Context

On the Web, `createRenderPipeline` returns at once and the browser's GPU process compiles later,
in order. ADR 0031's warm-up there was one job a frame on the page's thread, which nothing slowed
down: the whole queue was handed over in a few seconds, and every frame submitted meanwhile waited
behind it. On a recent high-end Android phone (Chromium 159's WebView) one pipeline took 80 ms on
average, so `PrecompileRequest::EVERYTHING` held the picture for most of a minute (issue #417).

Most of those pipelines are never drawn. A **family** (the scene's 17, the GPU T&L path's 22, the
linear light's 15, their twins) was built whole by the first draw that needed one of it. And the
Web host asked for the warm-up with MSAA on, before the preset that turns it off.

`wgpu` 29.0.4 implements `Queue::on_submitted_work_done` on both Web backends (a promise on
WebGPU; a fence that `Device::poll` reads on WebGL2). It has no `createRenderPipelineAsync`.

## Decisions

### 1. A family's pipelines are built one at a time

`family::Family<N>` is `N` slots and what builds one. A draw gets the slot it binds; nothing else
is built. Clones share the slots (`OnceLock`), so a warm-up fills the very family frames draw
from, and a pipeline another thread is building is waited for, not built again.

A warm-up job still means a whole pass. It fills every slot: of the family the renderer already
has where there is one, else of its own, which the renderer keeps or takes the pipelines from
(`adopt`). On the PC the workers therefore build what they built before, and the picture is the
same bytes (the goldens don't change).

"The pass is there" no longer means it is built: the plan asks its families (`unfilled`), and a
new `Scene` job fills the two the renderer is made with. A frame that needs a family still queued
does not take the job off the queue: it builds what it draws, and the job the rest.

### 2. Without threads, one step after a frame, once the last is compiled

The Web's `begin_frame` no longer builds a job. After `end_frame` has submitted the frame, the
renderer hands over **one step**: the next pipeline of the job in hand, or one pass that is no
family (the post stack's chain, the shadow map: a few pipelines). It then registers
`on_submitted_work_done` and hands over nothing until that is called. So:

- a frame waits for one step at most;
- `precompile_status().done` counts a job when the GPU process is through its last step.

The first step comes after the first frame's submit, so the first frame waits for none. A
`Blocking` request can't wait in a browser: it hands everything over at once, as before.

`on_submitted_work_done` rather than an error scope popped after the creation: it works on both
backends, and a scope would also take the errors the renderer's handler should see.

The same code runs natively behind a test hook (`pace_precompile`), with the precompile gate
standing for a GPU that has not finished.

### 3. The Web asks for what it draws, once it knows

`WebConfig::precompile` defaults to `CURRENT`, and the host makes the request when the first game
frame is due: after the pack's quality preset and, with `auto`, the calibration (whose timings the
warm-up would otherwise skew).

`EVERYTHING` is not queued behind it: each pipeline of it costs a slow frame on a phone, for
passes most players never turn on. A preset changed in a menu is followed (section 4): asking
again is for a loading bar.

### 4. A request follows what the frames turn out to use

A plan is made from the settings of its moment, and two things are only known later: that a
game draws with the post stack (the host asks before the first frame), and what no request
names (`EVERYTHING` can't know of linear light, linear blending or a 32-bit scene). With
families built at first use, both would compile variant by variant during play, where before
a whole family came with its first draw.

So once a frame has compiled something, under a warm-up that was asked for, and nothing is
queued, the renderer plans the requests again with what is in use now (post, MSAA, the linear
blend, the float scene's precision: the one frames draw with, or before any post frame the one a
request named last) and fills every family that frames opened and left incomplete: on the
workers, or paced without them. The game asks nothing again. The frame that opens a family still compiles the
pipelines it binds. With no request (`TRINO_PRECOMPILE=off`, `precompile: None`), nothing is
added.

A host's own request made after the game's (the Web's, at its first frame) doesn't undo it:
it keeps the precision the game named (`precompile_default`).

## Measurements

Pipelines that exist once `examples/castle64`'s first frame is drawn, headless, with the
repository's assets and the GPU T&L path on ("Web" is the profile, with MSAA turned on first as
the host does; a warm-up, where there is one, run to its end before the frame):

| Preset | Warm-up | Before | After |
|---|---|---|---|
| Low, Web | none | 88 | 8 |
| Low, Web | `CURRENT` | 100 | 59 |
| Low, Web | `EVERYTHING` | 239 | 239 |
| High, native | none | 92 | 13 |
| High, native | `CURRENT` | 114 | 114 |
| High, native | `EVERYTHING` | 239 | 239 |

The "none" rows are what the frame needs: 6 and 11 pipelines it builds because it binds them,
and the 2 full-screen copies a renderer is made with. On the Web that is now what exists when
the first frame is submitted, since the warm-up starts after it. Before, a renderer was made
with 40 there (the MSAA twins of a setting the preset then turned off), loading the models added
44, and the warm-up had begun. A warm renderer holds the same pipelines as before, except where
MSAA was off for good.

In the frames after, where glass, an additive glow, a cast shadow and water appear once the
warm-up has drained (`lazy_pipelines.rs`), a frame compiles 0 pipelines. Without section 4 it
compiled 3 with the post stack under `CURRENT` on the Web, and 2 under linear light after
`EVERYTHING` on the PC.

## Consequences

- A game on the PC with the warm-up off compiles each variant in the first frame that draws it,
  where it compiled a family at the start or at its first use. With one asked for, the rest of a
  family opened outside the request follows in the background; a variant drawn before the
  workers reach it still compiles in its frame.
- `set_msaa` compiles nothing: each multisampled pipeline comes with its first draw, or with the
  warm-up.
- A warm-up's `total` can rise again after it was done, when frames open something new. What
  measures a steady state (the browser self-test's heap soak) waits for `is_done` again.
- On the Web a loop that waits for `precompile_status` inside one task never ends, drawing or
  not: the answer comes between tasks. The engine checks' `shader precompile` step, which runs
  within one, makes its request `Blocking` there.
- A warm-up of `n` pipelines takes at least `n` frames on the Web, however fast the browser
  compiles: `EVERYTHING` in castle64 (239) is about 4 s at 60 Hz. No time budget per frame was
  built: how many are safe to hand over at once can't be told without a slow device to measure.
- A single pass that is no family can still be several pipelines in one step (the post stack's
  HDR set builds its ambient occlusion, shadow map and layer passes with the step that makes it).
- Not measured: how long a frame takes on a phone, or in any browser with a real GPU process.
  The tests hold the order of the steps natively, and the browser self-test runs the paced
  warm-up to its end in headless Chromium on WebGL2 (software); WebGPU was not run.

## Tests

`crates/platform-pc/tests/lazy_pipelines.rs` counts: what exists at the first frame at Low, one
step per frame behind a closed gate with nothing counted done, a family filled after frames
drew from it without a pipeline built twice, `CURRENT` following the frames into the post
stack, what `EVERYTHING` doesn't name filled behind the frame that opens it, and a host's
default request leaving the game's precision. `precompile.rs` and `precompile_blend.rs` still hold
a warmed renderer at 0 pipelines in frames.
