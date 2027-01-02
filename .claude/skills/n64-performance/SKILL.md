---
name: n64-performance
description: Measure and improve Trino's frame cost on the N64 — the TRINO_PERF_SCENE / TRINO_PERF_MODEL reports (emulated N64 time from ares, per stage and per model), the perf gates (PC work baseline + N64 ceilings), the calibrated cost model (trino_core::perf::N64_COST), how to compare before/after when code layout alone moves numbers, and what has and hasn't worked. Use for "make it faster on N64", "frame rate", "why is it slow on the console", T&L or backend changes that could cost CPU, or heavy new content.
---

# n64-performance

## How to measure (the tools, ADR 0038)

Before writing a timer, a hit counter or a sampler by hand (#69 did all three and deleted
them), use what is in the engine:

| Question | Tool |
|---|---|
| Is the change faster, or is it layout? | `cargo xtask perf ab --base origin/main --control` (8 paddings, each arm in its own worktree; the control is the base + a no-op patch) |
| Which part of a draw costs CPU? | `cargo xtask test n64 --trace`: zones `memo`, `eligible`, `rsp cmd`, `cpu tnl`, `rsp submit`, `water frame`, `water rings` per scene (`target/perf/n64-<scene>.json`) |
| Is the memo hitting? Uploads? Overlay switches? | the same run's counters (`memo_hit`, `memo_evict`, `tex_upload`, `ovl_switch`, `rspq_words`, …) on each `TRINO_PERF_SCENE` line |
| Where does the CPU spend time in general? | `cargo xtask test n64 --prof sample` (top functions per scene, its own cost printed) |
| How long does each RSP command take? | `cargo xtask test n64 --prof rsp` (µs per command, vertex, triangle, per overlay) |
| How many RSP instructions does a path run? | `cargo xtask rsp count --blocks` (pinned in `tests/perf/rsp_counts.toml`) |
| Read any of it again, or in the editor | `cargo xtask perf report <json>`; Profiler › Reports / A/B |

The `profiling` skill has the details (what each counter means, what the sampler charges
where). Instrumented ROMs (`--trace`, `--prof`) are other binaries: never judge a gated
number on them, and never bless from them.

## The numbers that count

`cargo xtask test n64` runs every `castle64::perf::SCENES` scene (hub, green-hills,
lava-land, sky-tower, throne — each a **fresh** game at its spawn after 60 idle
updates, then 4 measured update+render frames) and prints, per frame:

```
TRINO_PERF_SCENE:hub frames=4 update=272 render=78556 begin=2676 tnl=55014 sort=3808
  submit=12191 sprites=695 end=21 game=4148 vblanks=19 verts=1397 tris_in=661 clipped=20
  splits=199 backfaced=326 emitted=533 culled=1 draws=34
TRINO_PERF_MODEL:hub model=e2dd959e calls=3 us=8659 verts=264 tris_in=132 emitted=72 splits=0
```

- **Times** (µs, emulated N64 clock: ares emulates the count register; the shim
  converts exactly with `TIMER_MICROS_LL`): `tnl` = `tessellate` for all models,
  `sort` = batch depth sort, `submit` = handing triangles to the RDP (the CPU side of
  `rdpq_triangle`: at the pinned libdragon it is `rdpq_triangle_rsp`, so the CPU only
  converts floats and writes the rspq command, and the RSP does edge setup). Those
  writes are the cost: 3 × 8 + 2 = 26 words per triangle through a `volatile` pointer
  into the rspq buffer, which libdragon allocates with `malloc_uncached`. Measured with
  a throwaway shim that skips `rdpq_triangle` during the perf scenes: submit fell from
  22.4 to 10.0 µs per triangle, so `rdpq_triangle` is ~12.4 µs (~1 160 cycles, ~45 per
  uncached word). The Rust repack and the shim's conversion are the other ~10 µs, but
  they overlap the write-buffer drain of the previous triangle: removing the 12
  `div.s` per triangle made submit slower, not faster (1f). Only fewer words per
  triangle would help. `begin` = framebuffer acquire, **mostly waiting** (vsync/RDP — it
  swings 0.1–9 ms between runs, never judge on it), `game` = castle64's own render
  code, `vblanks` = VI interrupts during the frames (independent clock check).
- **Work** (deterministic, identical on every target): `verts` = vertex
  transforms (cache misses), `tris_in` source triangles, `clipped`, `splits`
  (DEPTH_SPLIT bisections), `backfaced`, `emitted`, `culled` (whole draws).
- **Per model** lines: the hot list. Map a handle to a name with
  `ModelId::from_path("models/<manifest name>")` (FNV-1a of the path) — or run the PC
  test below, which prints names.
- Code: `trino_core::perf` (`RenderProfile`, `CostModel`), the N64 renderer's
  `start_profile`/`take_profile`, `castle64::perf`, `apps/n64/src/lib.rs` step 5.

## RSP T&L (`rsp_trino.S`, ADR 0007)

Most castle64 draws never run `tessellate` on the N64. They go to Trino's rspq
overlay:

- **Lifetime rule.** Whatever a queued command points the overlay at (a water block,
  a ring block, an uncached mesh copy) must stay allocated until the RSP ran it
  (`trino_drain`, or the renderer's grave for meshes). The water oracle once dropped its
  `Box<WaterCmd>` before the drain; it passed by luck until the heap moved (#60) and then
  failed only on a 4 MB N64 (`rsp oracle water swell … color 199/255`). A failure that
  appears or vanishes with `--expansion-pak on|off` is a lifetime bug first.

- **Which draws.** `trino_core::render3d::rsp_eligible` (per draw) on meshes that
  `rsp_mesh_supported` accepted (once, at register):
  - static or rigid-skinned (one draw per joint, `rsp_rigid_draws`), unit normals,
    ≤ 64 segments;
  - Gouraud (model-space light, 3c), Flat (≤ `RSP_FLAT_SEG_TRIS` faces: flat copies
    keyed by their light ratios) or Unlit;
  - the whole bounding sphere inside the guard band and past NEAR (or every vertex,
    `rsp_hull_check`), so the CPU path would have clipped nothing;
  - since #69 also colored light, emissive and per-vertex fog (`rsp_trino_color`),
    textured meshes (`rsp_trino_tex`) and water (`rsp_trino_water`), each only when the
    CPU path would split no edge (`DEPTH_SPLIT`: `max_edge2`/`edge_box` against the
    view's depth row, `rsp_split_where`).

  Everything else stays on the CPU path, which is still the reference. `rsp_plan`
  (draws, triangles) is what every predictor (`perf_budget`, `scene budget`, PC strict
  mode) calls, so the PC and the ROM count the same split.
- **Four overlays, one per surface** (`rsp_trino`, `_color`, `_tex`, `_water`, the same
  `rsp_trino.S` assembled with `TRINO_COLORED`/`TRINO_TEXTURED`/`TRINO_WATER`): the
  white path keeps its bytes and its timings. Each has its own oracle in
  `apps/n64/src/n64/micro.rs` (`rsp_oracle`, `rsp_water_oracle`: worst vertex reported)
  and a CPU-vs-RSP pixel check.
- **How.** At register, the N64 renderer bakes an RSP copy in uncached RDRAM:
  segments of ≤ 32 vertices (s15.16 positions, s0.15 normals, colors) plus u8 local
  indices. A draw becomes one 27-word command: the clip-space matrix, the light, the
  tint and the segment table. The overlay DMAs each segment, transforms and lights it
  into DMEM, then calls `RDPQ_Triangle_Send_Async` per triangle. Commands are queued
  with the batch and submitted right after its CPU triangles.
- **Gates.**
  - `rsp_draws`/`rsp_tris` in the work counters: `perf_budget` applies the same rules
    on the PC, and the ROM must match exactly.
  - The oracle: screen vertices DMA'd back and compared with the CPU projection.
    Tolerances xy ≤ 2/4 px, z ≤ 64/32767, color ≤ 3; measured 1/4, 1, 1, rotated too.
  - The micro grid drawn both ways must match pixel for pixel.
  - The hub drawn both ways: 1200 samples, 0 may differ beyond 24.
  - `tests/golden/n64/castle64_hub.png`.
- **A/B without layout noise.** The micro scenes run twice (`micro-*-rsp`), and the
  castle64 scenes run again as `cpu-<scene>` with `set_rsp(false)`, in the same ROM.
  xtask prints both tables. Measured frames drain the queue (`trino_drain`: rdpq
  fence + rspq wait, charged to `end`), so RSP and RDP work counts in the frame.
  Cross-check with `vblanks`.
- **Traps, all measured:**
  - `vrcph/vrcpl` of an s15.16 w gives 1/(2w), so the matrix halves its w row;
  - z through z/w lost ~9 bits on rotated meshes, so the overlay derives z from
    1/depth as `0x7FFE − floor(1638/depth)`. With 0x7FFF it sat one unit behind the
    CPU path's truncation, and the doorway vanished into the wall;
  - one staging buffer: alternating two dropped every other pair of triangles;
  - v0 = 0 culls Trino's back faces (v0 = 1 culled every front face);
  - the shim keeps the 3D mode current for RSP draws and issues a SYNC_PIPE before
    the next mode change (rdpq's autosync never sees them);
  - textured RSP triangles need `minW · INVW ≤ 1` or RDPQ samples texel (0, 0)
    everywhere; `vrcp` overshoots up to 0.2 %, so W is stored 2^-7 smaller;
  - `VADD` consumes the VCO carry a previous `VADDC` left: clear it
    (`vaddc vtmp, vzero, vzero`) before a plain add;
  - `lsv`/`ssv` offsets are ±128 elements of the access size: a far DMEM label needs a
    base register;
  - a three-lane dot product summed from a vector you already modified reads garbage:
    sum the product's own lanes;
  - Newton steps saturate in s15.16 if `w + w/2` overflows: subtract first.
- **LLVM hoists float math out of `Option` payloads.** On the VR4300 a speculated
  float of an uninitialized `None` payload can be a denormal, which traps (unimplemented
  operation). Keep floats in plain fields with a flag (`RspFog { on, .. }`), not in an
  `Option<f32>` the hot path reads.
- **Per-vertex CPU work kills an RSP draw.** A float VR4300 step is ~25 µs per vertex:
  the water command's ripple deltas (one `ripple_sample` per vertex) cost ~2 ms of the
  river's piece. Put the per-vertex term on the overlay, or skip vertices out of reach.
- **A custom near plane leaves the RSP.** The overlay's z constant is `NEAR_PLANE * 0x7FFF`
  (1638, `VIEW_OFFSET` in `rsp_trino.S`): a camera whose `near` differs
  (`Camera3::near`, ADR 0054) is `RspReject::CustomNear` and every draw runs the CPU T&L. A
  roll costs nothing: the overlay's matrix holds the whole view. To lift the limit, send the
  constant in the draw command and measure it in ares.
- **Cost of the check itself.** A draw that falls back to the CPU still pays
  `rsp_eligible` (a `view·model` product and the sphere tests) outside the T&L timer,
  in `game`. `micro-culled`, 64 draws that never qualify, went 2.3 → 3.5 ms: about
  19 µs per fallback draw. That is ~0.1 ms for the hub's 5.
- **Limits.**
  - ares does not model RDP fill time, so on hardware the RDP may bind first.
  - `N64_COST` describes CPU-path draws only, and the editor HUD still assumes CPU
    T&L for everything. PC strict mode splits the frame (2026-10-16): 90 µs of CPU per
    RSP draw (`us_per_rsp_draw`) plus its triangles on the RSP.

## The gates (keep the data honest over time)

| Gate | Where | Checks |
|---|---|---|
| work baseline | `xtask/tests/perf_budget.rs` (`cargo test --workspace`) | every scene's T&L counters **equal** `tests/perf/castle64_work.toml` — runs the real `tessellate` on PC with a counting renderer; no emulator |
| cross-target | `cargo xtask test n64` (`xtask/src/perf.rs`) | the ROM's counters equal the same file (T&L determinism across targets) |
| time ceilings | `cargo xtask test n64` | `frame_us` (= update + render − begin) ≤ ceiling (+20% headroom), `tnl_us`/`sort_us`/`submit_us` ≤ ceiling (+35%), from `tests/perf/castle64_n64.toml` |

Intentional change: `TRINO_BLESS=1 cargo test -p xtask --test perf_budget` (work),
then `cargo xtask test n64 --bless` (ceilings + golden). **Bless after an
optimization too** so the gain is locked in. Review both TOML diffs: a number going
up is a cost the N64 pays.

## Code layout moves the numbers — read them like this

**RSP or layout? Read the stages** (2026-10-29, #122). When a scene moves after an
overlay change, compare the stage means over the paddings: an RSP cost shows in `end`
(the drain the CPU waits for at the frame's end) or, for a streamed scene, in `begin`'s
wait; a CPU layout move shows in `game` (the draw path outside the timed stages) and
swings `begin` the other way. `showcase-river`'s +0.5 ms after the palette branch was
`game` +0.47 with `end` 0.56 → 0.57, and a later build that moved only self-test code
measured it 0.7 ms *under* `main`: layout.

**Measure over layouts (2026-10-16, ADR 0012 §3).** `TRINO_N64_TEXT_PAD=<bytes>` links
that much padding into `.text` ahead of the Rust code: the same code, every function
moved. An external project's busiest 30 fps scene at one engine commit measured **25.1–28.1 ms
over seven paddings**. The two engine commits it had compared (25.8 vs 27.7 ms, "a
regression" from 344 bytes of unused methods) both sit inside that spread. Quote a perf
change as mean (min–max) over the same paddings before and after, e.g.
`for p in 0 352 2048 6144; do TRINO_N64_TEXT_PAD=$p cargo xtask test n64 …; done`. The
knob moves everything after the shim together (one axis of the layout space), so it
samples layouts rather than explores them.


- **The padding does not sample the layout inside the Rust code** (2026-10-16,
  ADR 0013 §4). It moves all Rust code as one block. A change that adds functions,
  or grows a hot struct (a 4-byte field in `StageTimes`, a `Vec` in the renderer),
  reshuffles code and data *within* that block. An external project's busiest scene
  moved +1.0 ms on average over 8 paddings (0/352/1024/2048/3072/4096/6144/8192) from
  a change whose white-light hot path was unchanged and whose RSP overlay was byte
  for byte the old one. So:
  - judge an N64 change over 8 paddings, against the baseline's 8 (the baseline in its
    own `git worktree` with its **own** `target/`: a shared one mixes the two trees' crates);
  - keep new code out of line and new state out of hot structs (a `static`, a
    carrier entry in an existing queue);
  - when a feature changes nothing a scene draws yet shows a shift, measure a
    control first: an inert, linked function of the same size on the baseline.
- **rspq reloads an overlay's code on every switch to it.** A bigger overlay costs
  every frame that interleaves it with rdpq (2D, CPU triangles), even when the new
  code never runs. Put a rarely used path in its own overlay (same source with a
  `-D`, see the held-back `perf/n64-rsp-colored`).
- ares is **bit-reproducible** for the same ROM (two runs → identical µs).
- But layout is not neutral: adding an unrelated 1 KB function moved hub `tnl`
  −10% and `submit` +20% (16 KB direct-mapped I-cache, 8 KB D-cache), while the
  frame total moved 5%. Hence the loose stage ceilings.
- So: **never claim a <10% stage win from one build**. A/B on *identical* code
  except the change (e.g. the memcpy link was A/B'd by toggling only the linker
  line), compare all five scenes, prefer the frame total.
- **Benches lie, scenes don't.** A synthetic `tessellate` loop on the door mesh
  (TEMP microbench) showed −15% for a restructure that was neutral-to-worse on the
  scenes. Judge only on `TRINO_PERF_SCENE`.

## The cost model (`trino_core::perf::N64_COST`)

T&L ≈ **7.1 µs/vertex + 17.3 µs/source triangle + 184 µs/draw + 25.5 µs/split**, plus
**~37 µs per emitted triangle** for sort + submit. Recalibrated on 2026-10-13 after the
throughput plan's Phases 1–3c. castle64 no longer splits, so the split term keeps its
Phase 1 value. A free fit came out degenerate (negative triangle term: vertices and
triangles run ~2:1 in real meshes), so the per-vertex term is the micro scenes'
measured 7.1 µs and the rest is least squares: 39 per-model points, mean error 11%,
scene totals −4…+9%. History: 16.6 / 26.1 / 278 / 22.3 / 30 before Phase 1, and
8.1 / 27.5 / 67.7 / 25.5 / 29.5 after it.

Trust the sum, ~31 µs of T&L per closed-mesh triangle (~50 µs with its share of sort
+ submit), not the split between the terms. The per-draw term also soaks up how code
layout treats small meshes drawn many times (castle64's blocks).

The model is used by:
- `cargo xtask model inspect`: "N64 cost estimate", with a warning above 25% of a
  30 fps frame;
- the editor Game view's budget HUD: the "N64 3D time" row, N64 profile;
- the `test n64` table: the `model est` column, plus a `note:` line when off by more
  than 25%.

### Collision (issue #66, the self-test's `physics` step)

`TRINO_PHYSICS_COST:` in `cargo xtask test n64` (ares, one build, the Expansion Pak):

| Query | Scan | `StaticWorld` grid |
|---|---|---|
| 64 rays over the 500-solid venue | 116 ms | 6.0 ms |
| 16 controller steps over the venue | 12.0 ms | 2.4 ms |
| castle64's hub frame (17 solids) | 169 µs | 183 µs |

- **The terms:** `N64_COST.us_per_collision_solid` (9.9 µs: a scanned body's frame per
  solid) and `us_per_grid_ray` (94 µs).
- **When to grid:** past a few dozen solids. Below that, the scan is fine.
- **Mind the RAM:** keep the physics code's instantiations few (meshes as trait
  objects); the base N64 heap is the binding constraint.
- **Over 8 layouts (#115, ADR 0035 §15):** venue rays 116 ms scan / 6.3 ms grid, steps
  12.3 / 2.9 ms, the hub's 170 vs 196 µs is layout noise. A 200-solid venue's physics
  loads in 3.3 ms from TSCN v9's baked section vs 6.9 ms re-gridding it.
- **Code is heap on the base N64 (#115).** The self-test ROM links every feature; diff
  `mips64-elf-size -A trino.elf` (`.text` + `.rodata`) and the `nm -S` symbol sizes
  against main's ELF (strip `::h…`, mind `trino_text_pad`). What cut #115's 65 KB:
  an enum probe instead of `&dyn Fn` closures per query, no `[T; N]::map`/iterator
  adaptors in hot-free code (`try_map` was 1.3 KB), the perf reports' `sort_unstable`
  (6 KB) as an insertion sort, and leaving test-only paths out of the N64 self-test.
- **Big blocks after frees: `runtime::heap_trim`.** newlib asks sbrk for a request's
  whole size when the top chunk is short, so free top + sbrk room don't add up;
  `trim_buffers` trims first (the micro scenes' 79 KB batch) and the global allocator's
  `trino_memalign` (shim) retries once after a trim. libdragon's sbrk keeps ~32 KB of
  its own before the stack, which `top=` includes. Code in Rust's `alloc` is inlined at
  every allocation site: a retry branch there cost 11 KB.

### Measured fixed costs (micro scenes)

The fit can't separate per-draw from per-vertex cost. The **micro scenes** measure
them directly (`apps/n64/src/n64/micro.rs`, run by `test n64` after the castle64
scenes). They are synthetic draw sets built in code: 64 one-triangle draws on screen,
the same 64 culled behind the camera, the same 64 through `draw_model` (zero rotation
/ yaw), and one 16×16-vertex grid (256 vertices, 450 triangles, facing the camera, no
clipping or splits) in Gouraud, Unlit and Flat, plus the grid with every triangle
listed twice (900 triangles, same vertices).

- `xtask/src/perf.rs` (`is_micro`, `micro_report`) keeps `micro-*` lines out of the
  gates and the bless.
- It **fails** if a micro scene's work counters are off: a number from the wrong T&L
  path (clipping, splits, back faces, a rejected blob) is worse than none.
- It prints the derived table after the castle64 table. The per-draw, per-vertex and
  per-triangle terms come from three equations:
  `A/64 = d + 3v + t`, `G = d + 256v + 450t`, `T = d + 256v + 900t`.
  Sort and submit per emitted triangle are read from the 64- and 900-triangle
  batches.
- `outside tnl` is the scene's `game` field per draw: `Mesh::from_tmdl`, the mesh map
  lookup and `Transform3::matrix`, which the `tnl` timer doesn't cover.

2026-10-13, on the Phase 0 ROM (emulated µs; cycles at 93.75 MHz):

| Cost | µs | cycles |
|---|---|---|
| culled draw (bounding-sphere reject), T&L | 32.8 | 3 070 |
| visible draw **setup** before any vertex (fit `d`) | **280** | 26 300 |
| draw call outside the T&L timer (parse, lookup) | 35–51 | 3 300–4 800 |
| `Transform3::matrix` (zero rotation or yaw; same cost) | 12.5 | 1 180 |
| per vertex, Gouraud | 28.1 | 2 630 |
| per vertex, Unlit | 33.3 | 3 120 |
| per front-facing, emitted source triangle (includes the 88-byte push) | 28.8 | 2 700 |
| per triangle all-in, Flat (its 256 position-only vertices included) | 67.3 | 6 300 |
| sort per emitted triangle | 2.4 | 220–230 |
| submit per emitted triangle | 22–24 | 2 100–2 300 |

How to read them:
- The visible-draw setup (280 µs) dwarfs the culled floor (33 µs). What lies between
  the cull and the first vertex is the `Setup`, `light.dir.normalized()` and the
  initialization of ~4.5 KB of scratch (vertex cache, `poly_a/poly_b`, split stack)
  in an 8 KB direct-mapped D-cache.
- Per vertex and per triangle are higher here than the scene fit's split suggests,
  because every grid triangle is front-facing and emitted. Real meshes reject about
  half as back faces. Use the fit for scene totals and these numbers for "what does
  one more draw / vertex cost".
- Sort is cheap. Submit costs 10× the sort per triangle.
- Unlit costs *more* per vertex than Gouraud on this build. That points at
  `Setup::finish` (4 `/ 255.0` divisions per vertex) and code layout, not lighting.

Recalibrate after any T&L or backend change. The `note:` line tells you when.
1. Collect the `TRINO_PERF_MODEL` lines of a run.
2. Least-squares `us ≈ a·verts + b·tris_in + c·calls + d·splits` over every line with
   `verts > 0`. numpy isn't installed; normal equations in plain Python are enough.
3. Check the scene totals.
4. Update `N64_COST` and its calibration test in `crates/core/src/perf.rs`.

**`Caps::N64.max_tris_per_frame = 4000` is not a CPU-T&L budget.** At the measured
cost, a 30 fps frame affords roughly 550–650 source triangles (300–400 before the
throughput plan), fewer with many draws. Strict mode stops at
`Caps::max_3d_us_per_frame` (N64: 50 ms of estimated 3D, i.e. 20 fps); `model
inspect` and the editor warn against a 30 fps frame. The
original KayKit door (1068 tris) read "27% of budget" and cost ~64 ms, two whole
frames. Trust the cost model.

## Where the time goes (2026-10-13, RSP T&L on (ADR 0007))

| Scene | Frame (ms) | ≈ fps | T&L (ms) | sort + submit (ms) | game (ms) | Draws |
|---|---|---|---|---|---|---|
| hub | 13.1 | **76** | 4.6 | 1.7 | 3.2 | 26 |
| green-hills | 7.3 | **137** | 2.1 | 1.0 | 2.2 | 16 |
| lava-land | 7.3 | **136** | 1.8 | 1.0 | 2.3 | 16 |
| sky-tower | 7.2 | **139** | 2.2 | 0.8 | 2.3 | 19 |
| throne | 8.4 | **119** | 3.6 | 1.6 | 2.0 | 12 |
| cpu-hub | 38.0 | 26 | 23.1 | 10.7 | 3.1 | 26 |
| cpu-green-hills | 19.4 | **52** | 11.0 | 5.2 | 2.1 | 16 |
| cpu-lava-land | 21.1 | **47** | 12.0 | 5.8 | 2.1 | 16 |
| cpu-sky-tower | 18.5 | **54** | 10.4 | 4.8 | 2.1 | 19 |
| cpu-throne | 15.4 | **65** | 8.8 | 3.7 | 1.8 | 12 |

- Hub T&L by model (ms, calls):
  block_brick ×7: 2.0; block_grass ×1: 0.8; block_roof ×3: 0.6; block_castle ×3: 0.6; door_frame ×3: 0.2; player_arm ×2: 0.1; player_leg ×2: 0.1; star ×1: 0.1; boar ×1: 0.1; player_torso ×1: 0.1; shadow ×1: 0.1; door ×1: 0.1.
- 21 of the hub's 26 draws (545 of 605 source triangles) run on the RSP overlay
  (`rsp_trino.S`). The CPU keeps the draws that need clipping (the grass floor and
  walls crossing the near plane or the guard band), the billboards and the fogged or
  textured ones.
- The CPU T&L left (4.6 ms in the hub) is those few clipped draws; `game` (castle64's
  own render code, ~3 ms) is now a third of the frame.
- Same ROM, CPU T&L instead (`cpu-hub`): 38.0 ms. ares does not model RDP fill time,
  so real hardware may be RDP-bound before it is CPU-bound.
- **The enemy is not the problem.** A boar is one RSP draw now.

## What worked, what didn't (keep this list honest)

`N64_COST.us_per_blob` (111 µs: a blob shadow's four corners projected on the CPU and two
textured triangles, 103–113 µs over two builds and both RAM tiers) comes from the
self-test's `shadow cost` step (22 casters with and without blobs, `TRINO_SHADOW_COST:`).
The step fails when that frame passes 33.3 ms. Blobs are built after the opaque batch
(`flush_shadows`), so the RSP draws keep their I-cache locality; a projected `Mesh`
shadow runs the CPU T&L (two a frame at most). The scene budget adds the blobs' time.

`N64_COST.us_per_billboard` (44 µs: two CPU-submitted textured triangles) carries the
impostor measurement below into the estimates: the editor's budget HUD adds it per impostor drawn, and
the LOD panel and the impostor section print it next to the mesh's CPU-path cost.

| Change | Result on the scenes |
|---|---|
| **Palettes on the RSP** (#122, ADR 0018 §9): the slot in the RSP copy, `TrinoCmd_DrawPal` on the colored/textured overlays, never memoized | `micro-palette` (16 recolored figures, CPU vs RSP in one ROM) 51.19 → **7.18 ms**, its T&L 27.20 → 1.45 ms (~90 µs of CPU per palette draw). castle64 within its spread. `showcase-river` read +0.5 ms in a first build (RSP drain and T&L unchanged, the move in `game`/`begin`) and 25.34 vs `main`'s 26.02 once only self-test code moved: layout |
| **#69 part 2** (ADR 0018 §7): ripples and rings on `rsp_trino_water`, two vertices per pass, static + frame water blocks, `trino_rsp_flush` for streamed commands, the water texture kept in TMEM, `trino_cache_create` on the arena, `water_plane` in the command, `words_eq`, water-memo eviction | `micro-river` 10.48 → **1.78 ms** (its T&L 6.39 → 0.94), `showcase-river` 75.17 → **26.21 ms** (8 paddings). Biggest single steps: the RSP flush (drain tail 0.8 → 0.35 ms), the TMEM residency (−0.25 ms CPU), the memo eviction (a full self-test run had rebuilt the river every frame: T&L 1.84 vs 0.97). castle64 +0.3…+0.8 ms = layout (a six-line patch to the baseline gives the same numbers); hub golden identical |
| Indirect RSP command (`DrawAt`: the command image in the cached arena, 2 queue words instead of 27–46) | **no gain**, reverted: `submit` was already 35 µs for the river; for colored/textured commands it was slower (the showcase's `submit` 1.2 → 10 ms) |
| **Text in runs** (`trino_text_run`: up to 32 glyphs per FFI call, on-screen glyphs straight to `__rdpq_texture_rectangle` with the constant steps `1024 / scale`) + **`GlyphIndex`** (O(1) lookup below codepoint 256; left-aligned text no longer measures its lines), 2026-10-16 | an external project, mean (min–max) over 4 paddings: busiest scene 26.3 (25.1–27.7) → 25.1 (24.8–25.3) ms, two UI-heavy scenes 28.0 → 26.3 and 28.5 → 26.8, UI-only 11.3 → 9.6, its densest far view 56.7 → 54.2; the `sprites` stage −1.0…−1.8 ms (~210–310 2D draws a frame, `draws2d=` in `TRINO_FRAME`). The spread shrank from ~2.6 to ~0.5 ms: fewer, tighter hot functions are less layout-sensitive. Goldens identical |
| Local lights folded into `tessellate_joints` (never-taken branches, zero-sized generics, 2026-10-15) | **worse with no light set**: the static body 15.6 → 18.0 KB (past the 16 KB I-cache); `micro-tris` T&L 21.5 → 29.0 ms, `micro-gouraud` 12.0 → 17.5 ms. Moved to `render3d/lit.rs` (a copy, dispatched only for lit draws): back to 21.9 / 11.9 ms, body 0x3d04 again |
| Decals (`DrawFlags::DECAL`, `micro-decals` vs `micro-quads`, 16 quads) | 0.47 ms each on the CPU against 0.22 on the RSP, mostly per draw: 8 in view at 60 fps, 16 at 30, marks of one texture in one mesh (ADR 0066 §3) |
| Local lights in castle64's throne room (4 torches, cap 2 per vertex, `ground_pool` decals) | throne 9.3 → 16.0 ms: the star lit on the CPU (0.14 → 1.3 ms), the castle blocks' lit vertices (+0.6 ms), pools/posts/flames on the RSP (~1.2 ms) and the RSP drain. Torch posts lit by their own light cost ~1.7 ms each on the CPU: drawn Unlit on per-vertex tiers |
| Impostors (props as textured billboards at a far zoom, an external project) | **worse on the N64**: far view 29.8 → 35 ms, the busiest scene 58 → 66 ms. Textured triangles are CPU-submitted (~22 µs each, 52 rspq words), costing more than the RSP time they save. On the 3DS the same impostors doubled the far view's rate (Azahar). An N64 impostor would need an RDP rectangle with depth |

| **Memo sets + placed keys + plain RSP counters** (GitHub #139, 2026-11-07): the memo is 4-way set associative with LRU replacement (`memo::WAYS`, `store_at`/`touch`); `MemoKey::placed` keys a draw by its translation's cell (16 low mantissa bits cleared) and the hit compares the exact view-rotated translation, re-placing the command like a pan; `count_rsp` bumps two counters (no `TnlStats` sums), `RenderProfile::record_rsp`; one copy per hit (`push_words`). Found with the PC sampler on both pins of an external project | that project's scenes, mean over 8 paddings, e02ca22 → `main` e467862 → this: busiest 24.29 → 29.92 → **24.40 ms**, UI-heavy 28.79 → 33.67 → **28.68**, 3D only 21.87 → 25.10 → **19.99**; still over e02ca22: frames where every draw misses (camera transitions 37.3 → 53.4, +3.3 over `main` from the set search) and the far/rain views (+1.9–3.1 ms), followed up in #147; memo misses 29 → 10 a frame (27 evictions → 8). Its goldens and castle64's byte-identical. The regression was not one commit: ~5 pairs of draws sharing a direct-mapped slot (birthday bound at ~100 draws in 1024 slots) rebuilt each other every frame, walking figures missed every frame, and `count_rsp`/`MemoKey`/`memo::slot`'s `%` added up per draw |
| **Draw memo** (`trino_core::memo`, N64 renderer): a draw repeated under the same camera and light reuses last frame's 27-word RSP command (key: model, matrix bits, tint, shading, generation) | an external project's 93-draw scene 25.9 → 23.5 ms. The CPU then issues draws faster than the RSP draws them: waits show up in `tnl` (streamed) |
| **Pan patch** (`RspPan`, `rsp::patch_translation`): the memo survives a camera that only translates (pan, zoom along the view axis); a hit re-tests `rsp_band` and rewrites the command's translation column, bit-identical to a rebuild | panning over a 105-draw scene 36.4 → 28.3 ms. Needs the game's camera to keep the view rotation exact under a pan (eye − target exactly representable) |
| `to_i32` instead of `as i32`; one `view·model` per draw (`rsp_eligible_mv`); tint quotients from a const table | a 207-draw scene 47.2 → 46.6 ms (layout noise). Measured hot: 16 saturating casts 22 µs, unchecked 6.5 µs |
| Static batching (`build_batch`, props merged per area; **reverted**) | 207 → 96 draws but 47 → 53 ms: the batches carried their hidden and off-screen parts, and the RSP (already ~35 ms for that geometry) became the bound |
| Unstreamed RSP draws (`set_rsp_stream(false)`) with the memo | **worse**: 23 → 35 ms. The flush at the first sprite blocks the CPU on a full rspq while the RSP sat idle during the world. An A/B that toggled streaming mid-run said the opposite: compare from boot |
| T&L scratch (`poly_a/poly_b/stack`, 3.8 KB) initialized once per draw, not per triangle | hub render 640 → 259 ms, goldens identical |
| Sort 8-byte keys `(group, painter_key)` instead of moving 88-byte `ScreenTri`s; explicit tie-break | 259 → 190 ms; same order on every backend |
| Link newlib's `memcpy/memset/memmove/memcmp` (Rust's weak generic ones won) | update −10%, T&L −0.4…−1.6% (kept; `check_mem_symbols` guards it) |
| Light declared by castle64 every frame (it inherited the showcase's fogged light) | hub 190 → 175 ms (fog/colored-light path off) — a correctness fix that also measured right |
| **Content rebuilt in Blender** (`tools/blender/castle64_models.py`): KayKit doorway 1068 → 75 tris, boar 120 → 70, stage door 60 → 44, player parts −10…20%, only faces a camera can see | frame: hub 174 → 88.5 ms, the stages −3…−14% (same ROM code: a clean A/B) |
| Bake reorders triangles/vertices for the 32-slot vertex cache (`MeshData::optimize_vertex_order`) | Blender exports: transforms 3/tri → 2/tri (boar 210 → 140) |
| **Back faces rejected before clipping/splitting** (view-space triple product, `tessellate`) | frame −8…−17% more (hub 88.5 → 76.2, throne 52.2 → 43.4); splits −60…−80%; `emitted` and every golden (PC, N64, 3DS) identical |
| **RSP band 4× the screen** (`RSP_BAND`): the overlay never clips, so `rsp_eligible` accepts spheres up to 4× the half screen (the CPU guard band stays 1.5×); wholly outside 1.5× still takes the CPU cull. `RSP_MAX_DEPTH` 16000 → 6000 keeps s15.16 clip x in range | castle64 hub 13.4 → 10.6 ms, sky-tower 7.4 → 6.0; a large isometric scene 100 → 70 ms (props at the screen edge had been CPU-clipped, 3–4 ms each). castle64_hub golden: 10 px on two tower silhouettes |
| **Resident text atlas** (`trino_text_begin/glyph`): a font atlas that fits TMEM (I4/I8 ≤ 4 KB, CI ≤ 2 KB) uploads once per string (and not at all while it stays resident), glyphs are texture rectangles; plus a 2D blit mode/tint cache in the shim | an external project's UI-only frame 31.6 → 13.5 ms → 11.1 (layered replay). castle64 (its 96×60 CI4 font does not fit) unchanged |
| **`fill_rect`** (no texture) for UI rectangles | small (−1 ms) once text was resident: the per-blit cost was the TMEM upload, not the rectangle |
| **`set_rsp_stream`** (opt-in): RSP draws go to the overlay in chunks of 8 as they are issued, so the RSP rasterizes while the CPU issues the rest | a large isometric scene 35 → 24 ms (submit 9 ms → 0: overlapped). The "hang" under heavy 2D traffic (`RSP CRASH … display_get`, `[halt broke … sig7]`) was a lost RSP wake-up, which chunks of 8 only made rarer; fixed by `docker/n64/rsp-lost-wakeup.patch` (AGENTS.md › Pitfalls) |
| Per-vertex cached projection + no-copy fast path in `tessellate` | neutral (±2%) — reverted |
| Hot loop compacted (`#[inline(never)]` vertex/flat/general paths) | +3…+17% worse — reverted |
| `opt-level = "s"` for the ROM | worse everywhere — not adopted |
| **RSP T&L** (ADR 0007): `rsp_trino.S`, an rspq overlay that transforms, lights and projects static Gouraud/Unlit meshes in fixed point and calls libdragon's `RDPQ_Triangle_Send_Async`; `rsp_eligible` picks the draws (no clipping needed, white light, no fog, opaque, untextured) | same ROM, CPU → RSP: **hub 38.0 → 13.1 ms (−65%)**, stages −45…−65% (7.2–8.4 ms). Hub vblanks 11 → 4 per 4 frames. Output: a new N64 golden (`castle64_hub.png`, mean 0.05/255 from the CPU path), every other golden identical |
| Phase 4 spike (desk): the pin has rspq overlays and `rsp_rdpq_tri.inc`; preview (for tiny3d) is 4 609 ahead / 272 behind the pin | ADR 0007 proposed: a custom overlay on the pin. No microcode yet |
| **3d** `Caps::max_3d_us_per_frame` (N64 50 ms): PC strict mode panics when a frame's `N64_COST` estimate exceeds it; `model inspect`, the HUD and the model inspector show time against a 30 fps frame instead of a share of 4000 triangles. `N64_COST` refit after 3c (7.1 / 17.3 / 184 / 25.5 / 37) | tools only; the ROM's frame moved −0.3…−1.1% (layout). Goldens and counters identical |
| **3c** Model-space lighting on the static Gouraud path: for orthogonal model matrices with uniform scale, or any per-axis scale when every normal lies on an axis (boxes, and castle64's boar), light `n_local · (Rᵀ·l)` and skip the per-vertex normal transform, sqrt and division. The mesh's `unit_normals`/`axis_normals` are checked once at parse; the tolerance is 3e-3 because the core's sin/cos make rotations orthonormal only to ~1e-4 | T&L −11…−14% in four scenes, throne −2.8%; frame −4…−7%, throne +1.1% (`game`, unchanged code, +17…21%: layout). Boar −29%, doors −17…−27%, player −9…−18% per model. Expected to move output, but every golden and the work baseline stayed byte-identical |
| **3b** One `1 / z` per projected vertex shared by the projection (`x · focal · inv`) and the z-buffer depth (`1 − NEAR · inv`), instead of three divisions | frame −2.5…−3.5%, T&L −4…−5% in every scene. Expected to move output, but every golden (PC, N64 pixel-exact, 3DS) stayed byte-identical and the work counters equal |
| **3a** `split_policy`: DEPTH_SPLIT only for fogged, textured or translucent draws (tint or vertex alpha < 255); opaque draws go unsplit, since per-vertex z `1 − NEAR/z` is affine on screen | frame hub −17%, lava-land −30%, throne −45%, green-hills −7%, sky-tower +0.5%; castle64 splits 199/30/211/4/252 → 0, emitted hub 509 → 310, throne 341 → 89. Output-moving: work baseline, 3DS golden (mean 0.006/255, a few pixels); N64 showcase golden identical (fogged scene keeps its splits); N64 hub/lava/throne checked by eye in one-off dumps, no z-fighting |
| **1i** T&L code size: each `tessellate_joints` instance `#[inline(never)]` and the 5-plane clip in one `#[cold]` `clip_frustum` | `tessellate_with` was **60 KB** (static + two skinned paths + five inlined clip planes, ~4× the 16 KB I-cache); now 1.9 KB + 13.9 KB static path + 6 KB cold clip. Frame −4.5…−7.9%, T&L −8…−12% in every scene. Goldens identical. (Not the reverted 2026-10-13 attempt, which split the hot loop itself) |
| **2a** castle64 coins as billboards (`draw_billboard` of the HUD's `S_COIN`, width `0.8·max(|cos spin|, 0.15)`); `billboard_with` reuses the `TnlContext` | coins' T&L gone (hub 3.4 ms, stages 1.6–3.4 ms), sort/submit/`game` +0.3–0.4 ms each (textured batch). Frame: throne −8.9%, green-hills and lava-land −4.9%, hub +0.3%, sky-tower +0.9%. That build was an unlucky layout: the micro scenes, identical code with no billboards, got T&L +17…+34%. Output-moving: 3DS golden (round sprite coins), work baseline −coin counters |
| **1h** `Mat34::from_rotation_scale_translation` skips the software sin/cos for `+0.0` angles (`sin(0) = 0`, `cos(0) = 1` bit-exactly, pinned by a test) | `game` −15…−18% in every scene; `Transform3::matrix` 26 → 7 µs per draw with zero rotation, 26 → 12 µs with a yaw. T&L +4% in two scenes (layout). Frame −1.4…+1.6%. Kept on the `game` stage win |
| 1f One `trino_tris(ptr, n)` FFI call per batch (packed 48-byte triangles) and a 256-entry `c / 255.0f` table instead of 12 `div.s` per triangle in the shim | submit **+3…+6%** in every scene, frame −1.5…+4.6%: reverted. The submit is store-bound, not compute-bound: `rdpq_triangle_rsp` writes 26 words per triangle into the rspq buffer, which is `malloc_uncached`, and the divisions ran while the write buffer drained (likely; consistent with the skip-`rdpq_triangle` experiment above) |
| **1e** Tint quotients `tint / 255.0` hoisted from `Setup::finish` (per vertex) into `Setup` (per draw); same operations, same order | frame −8…−14%, T&L −12…−20% in every scene (hub 64.9 → 56.8 ms, sky-tower 25.2 → 21.6). `div.s` in the static vertex closure 15 → 3 (the normalize and fog remain). Goldens identical |
| **1d** Vertex fetch through fixed-size records (`as_chunks`: `&[[u8; 12]]` positions/normals, `[[u8; 4]]` colors, whole-triangle index records): one bounds check per attribute instead of one per byte, none per triangle | frame −5…−14% (green-hills 34.4 → 29.5 ms, sky-tower 28.8 → 25.2); T&L −10…−20%; Gouraud per vertex 21.7 → 15.8 µs. Goldens identical. The floats are still assembled from bytes (24 `lbu` + shifts per vertex, ~100 cycles of ~1 500); byte-swapping at register was not worth its RAM |
| **1c** `MeshLayout`: each TMDL validated once at register, the draw's `Mesh` rebuilt from byte spans (`Mesh::from_layout`) instead of `Mesh::from_tmdl` per draw (all three backends) | `game` −13…−20% in every scene; culled draw outside the T&L 25 → 16 µs. T&L +8…+12% with unchanged `tessellate` code and submit −17%: layout. Frame −0.1…+3.8% (green-hills). Kept on the `game` stage win |
| **1b** `TnlScratch`: vertex-cache payload, clip polygons, split stack and the skinned joint matrices (~9 KB) owned by the backend and never cleared; only the 32 cache tags reset per draw | **frame −12…−15% in every scene** (hub 80.0 → 70.2 ms, green-hills 38.8 → 33.2); T&L −19…−22%; visible-draw setup 248 → 58 µs. `submit` +20% from layout. Goldens identical |
| **1a** `TnlContext`: view, focal (software sin/cos), guard band, `ldir`, light factors once per `set_camera`/`set_light` instead of per draw (all three backends; `tessellate_with`) | culled draw T&L 33 → 16 µs, visible setup 280 → 248 µs; scene T&L −0.5…−2.6% (throne +1%), but `game` +15…+22% from layout: `Transform3::matrix`, which didn't change, went 12.5 → 36 µs per draw (micro-trs). Frame −1.2…+1.9%: neutral, kept because the work it removes is measured |

## Big isometric scenes (an external project, 2026-10-14)

An isometric scene with ~100 draws and ~4,400 triangles per frame went from 107 to 24 ms
of emulated N64 time. The lessons that generalize:

- **Depth precision is the near/far ratio, not meters.** At 30–60 m from the camera,
  `1 − NEAR/z` with NEAR = 0.05 resolves about 1 m on the N64's 16-bit z. Drawing the
  world at 1/128 scale (camera too) makes a step about 1 cm, and the near clip becomes
  6.4 m. That is the cheap answer to BACKLOG P1 #5 for wide shots.
- **Cull against the screen in the game.** The engine culls at the guard band, so
  anything just off screen still costs T&L.
- **Split big pieces** (fences, walls, floors, roofs, ground) that don't fit the RSP
  band, rather than letting them clip on the CPU.
- **The RSP lights only orthogonal, uniformly scaled matrices** (or axis normals). A
  stretched sloped mesh (a roof) falls back to the CPU; bake the light into its
  vertex colors (in display space) and draw it `Unlit`.
- **Quarter-turn yaws as hand-built matrices**: exact 0/±1, no software sin/cos.
- **Measure what you can't see:**
  - `N64Host::measure` reports per stage, the top models (`TRINO_FRAME_MODEL`) and
    the real fps from vblanks (stages exclude `begin_frame`'s wait, and streamed RSP
    work only shows up there);
  - a host-injected clock (`debug_clock`) times the game's own render code;
  - a no-GPU counting renderer that runs `rsp_eligible` gates the work split on the PC
    (a project-side test drawing every view).
- **2D on the N64:** per-glyph blits re-upload TMEM, about 50 µs each. Keep the font
  atlas within TMEM in I4 (white ink, **black** transparent texels: I-formats take
  alpha from RGB) and group a layer's text.

## Reading the ROM's machine code

Before guessing where CPU time goes, look at what the compiler emitted:

```sh
docker run --rm -v "$PWD/target/n64":/w -w /w trino-n64:latest \
  sh -c 'mips64-elf-objdump -d --no-show-raw-insn trino.elf' > /tmp/rom.S
```

Check code size first: `mips64-elf-nm -S --size-sort -C trino.elf | tail -30` in the
same image. Code is RAM on the N64: for a feature, diff both ELFs' symbol sizes by name
(strip the `::h…` hash and `.llvm.N` suffixes) against main's; #112 found +33 KB of its own
and, under it, one copy of the UI per `Ui<N>` size (60 KB), now shared (`UiCore`). Closures
don't inherit `optimize(size)`: move big ones into `fn`s. A hot function near or above 16 KB (the I-cache) is a lever on its own:
`tessellate_with` was 60 KB until 1i. Code layout then moves less between builds too.
`optimize(size)` readers don't take an `#[inline]` hint either: a blob parsed in a hot path
reads one record with one checked `first_chunk` and `#[inline(always)]` field helpers (the
collision mesh, 2027-01-02: -0.4 ms of a 5.7 ms update).

Then find the function (`grep` its mangled name, e.g. `tessellate_joints`) and count
`div.s` (~29 cycles each), `cvt`/`trunc`, `jal` targets (non-inlined helpers,
`panic_bounds_check`) and `__*sf*` libcalls. Findings on 2026-10-13:
- no soft-float;
- `rd_vec3` not inlined, with 12 bounds checks per call;
- 15 `div.s` in the static vertex closure;
- the shim's `trino_tri` divides 12 color bytes by 255 for every triangle.

They are in `docs/plans/n64-throughput.md`.

## Per-draw CPU cost and the RSP floor (2026-10-15, an external project)

- **Per RSP draw, cold:** ~140 µs of CPU: the mesh lookups and `Mesh::from_layout`,
  `rsp_eligible` and the command build. Even hot (the same draw twice), eligibility
  costs ~24 µs and the command ~30 µs. On the VR4300 in ares, FP latency and FP
  compare-and-branch dominate:
  - a saturating `as i32` is ~70 cycles of compares around a 5-cycle truncation;
  - a 3×4 matrix product is ~8 µs.

  Use `math3d::to_i32`. Never compute `view·model` twice. Memoize what repeats.
- **The RSP floor:** about 6 µs per source triangle, plus a per-draw overhead.
  - A 5,600-triangle view needed ~35 ms of RSP time on its own (measured with
    streaming off: everything submits at the end).
  - At 30 fps that means ~3,500–4,500 triangles in the heaviest view. Past that,
    cutting CPU time no longer moves the frame: cut triangles (lighter console
    variants), draws, or what is shown.
- **Predicting it before the console:** `trino_core::render3d::rsp_check` names the
  rule that keeps a draw off the RSP (`RspReject`: colored light, fog, translucent tint,
  textured or skinned mesh, flat shading, emissive, double-sided, off screen, crossing
  the near plane…); `rsp_eligible` is `rsp_check(..).is_ok()`. `trino_scene::budget`
  turns a scene and camera into the N64 frame: CPU (`N64_COST` on the off-RSP draws'
  T&L and the billboards) vs RSP (`us_per_rsp_tri` × its triangles), the slower one
  wins. `cargo xtask scene budget <scene> [--platform] [--json]` prints it; the editor's
  Game view and Inspector show it. Its T&L work equals the PC renderer's counters on the
  N64 profile (`xtask/tests/scene_budget.rs`).
- **Measuring:**
  - Profiled frames drain the RSP/RDP at `end_frame`, so they never overlap the next
    frame. Treat them as pessimistic.
  - Time the game's own render code with a same-ROM switch that skips the
    submission. That split CPU 4.6 ms from engine 29 ms in one run.
  - A `TRINO_FRAME` scene must not include a camera transition (an eased zoom):
    with the memo, every frame of the transition is a rebuild.

## Draws of a scene made of pieces (ADR 0134)

Every RSP draw costs the CPU about 90 us (`N64_COST.us_per_rsp_draw`), so a building of kit
parts is bound by its draws, not its triangles. Mark the pieces `static: true` and read `cargo
xtask scene budget <scene> --platform n64`: each cluster with its bytes and the CPU it saves,
and what stays apart with why. `[products] merge_kb` (64 KB base) is the memory it may take;
clusters are 8 m and 1536 vertices so that they are still culled and stay on the RSP
(`crates/asset-pipeline/tests/merge.rs::a_cluster_stays_on_the_rsp`).

## Remaining levers (BACKLOG P0)

The throughput plan (`docs/plans/n64-throughput.md`) is done, including Phase 4: RSP
T&L. Every castle64 scene costs 7–13 ms of emulated time (vsync caps it at 60 fps).

- **Grow the overlay's coverage**, one feature at a time, each behind the same
  oracle + parity gates:
  - near/guard-band clipping, so big floors and walls leave the CPU (the hub's
    remaining 4.6 ms of CPU T&L);
  - Flat, fog, colored light, emissive;
  - textured draws, rigid skeletons.
- **Teach the cost model the RSP**, so the editor HUD and `model inspect` stop
  overestimating eligible draws (strict mode has the split since 2026-10-16).
- **Real hardware**: ares doesn't model RDP fill time. Measure there before chasing
  CPU time further.
- Deferred: hub blocks merged per chunk (2b, ~1–2 ms on the CPU path).

## Water and the showcase river (2026-10-17, ADR 0015)

- `showcase-river` (`showcase::perf`, run by the N64 self-test after the castle64
  scenes and gated in both baselines): the showcase's scene camera with the hero
  wading and two ripples. All 46 draws stay on the CPU (colored light and fog).
  The frame is ~284 ms in ares.
  - The river: 12.5 ms of CPU T&L (129 vertices, 168 triangles counting 2 rings).
  - The carved terrain: 20.6 ms, mostly fog depth splits.
- Water never takes the RSP (`RspReject::Water`). ~25 µs per source triangle on the
  CPU path means 128 triangles can't meet a 1.2 ms budget. Only an RSP water command
  can (BACKLOG › "Water on the RSP").
- **Fog splits only inside the fog's band** (`fog_split_band`): an edge wholly before
  the fog's start or past its end keeps one factor, and bisecting it changes nothing.
  The rule is exact (no counter or golden moved for castle64); the terrain went from
  864 to 738 splits.

## Hang or slow run? (2026-10-16)

- The harness has a total timeout (`TRINO_EMU_TIMEOUT`, 300 s) and an idle limit
  (`TRINO_EMU_IDLE`, 120 s without an output line). `stalled: … after step X` is a hang;
  `timeout: … still printing` is a slow host (a full self-test is ~2 min on an idle
  machine and ran 3× slower under memory pressure from parallel builds).
- In test mode the ROM arms a stall watchdog: `TRINO_STALL: … waiting in <phase>; SP_STATUS
  DP_*` after 4 s of emulated time with no frame and no log. Phases: `display_get`,
  `drain (rspq_wait)`, `frame_end (rdpq_detach_show)`, `frame`, `between frames`. A stall
  with no `TRINO_STALL` line is the emulator itself.

## A football match at 30 fps (Solid Eleven, 2026-10-16)

22 players, a referee, a stadium and a HUD: 26.6 ms avg in ares, 76 of 77 draws on the
RSP (iteration 2, with 15-part bodies split into kit legs, a shadow per player and the
hull check: 30.9 ms over four code layouts, all 83 draws on the RSP). What got it from
48.7 ms there:

- **The sim was the cost, not the draws.** Chasers and keepers each predicted the ball
  on their own: about 740 ball steps a tick. One shared trajectory per tick (`ai::Traj`)
  needs 72. Measure `update=` in `TRINO_FRAME` before touching the renderer.
- **Ground:** coarse tiles far, fine tiles near, each culled by its exact rectangle.
  A big quad whose vertices cross the band under the camera leaves the RSP
  (`ClipBand`). A draw whose sphere crosses but whose vertices don't is now kept on
  the RSP by `rsp_hull_check` (vertex by vertex, only when the sphere fails).
- **Draw memo:** snap the camera's focus to 1/4096. Then `target - eye` stays bit-exact
  while the camera pans, and the stadium's draws only patch their translation.
- **Far LOD per part:** past a depth of 30, players drop their arms.
- **Levels made by the bake** (`lods` on the model, `lod: Auto` in the scene; #376, ADR 0132) start at
  two ninths of the PC's distance here: 240 lines show an error 4.5 times smaller. They are the
  cheapest triangles to lose, and they cost RAM: each level is a model at boot, or in its group
  (`cargo xtask assets report` counts them). A level change is one memo miss, not two: consoles
  switch at once, with a 10 % band so a breathing camera doesn't rebuild a draw every frame.
- **Strict mode splits CPU and RSP now** (it used to price every draw as CPU T&L, and
  about 100 draws tripped its 50 ms). Still gate with `rsp_check` per draw on the host
  (`solid_eleven_budget.rs`: every match draw on the RSP) and with `n64_max_frame_us`
  on the ares run: the RSP side is an estimate.
- **One draw per kit leg** (iteration 2): shorts and sock were two draws per leg. Each
  (shorts, socks) pair a match can dress is one baked-color mesh (`se_leg_kNN`, 30 of
  them, listed by `team::LEG_KITS` and checked by `the_leg_kit_list_is_baked`), so a
  console player is 7 draws. Draw count is what the N64 pays for.

### Iteration 3 (2026-10-17): CI ran 3.6 ms slower, and where a body's time goes

- The same commit measured 33.9 ms in CI and 30.3 ms locally (pad 0). CI builds with
  the newest nightly and other paths, so its layout isn't any of the local paddings.
  Keep ~3 ms of local headroom under a gate.
- Bisect a frame by switching game code off in a scaffolded project and timing it in
  ares (scaffold, `cargo xtask test n64 --project <dir>`, read `TRINO_FRAME`). In Solid
  Eleven the HUD cost ~0; the players cost 15.5 ms. 3.4 ms of that was posing, and the
  rest was draws.
- An RSP draw that misses the memo spends ~110 µs *before* the `tnl` stage (key, mesh
  lookups, `rsp_check_mv`, `view · model`). It showed up by charging that span to the
  unused `sort` stage. So a moving body part costs ~0.2 ms of CPU.
- What paid: far players (beyond 24 m) drop their arms and blob shadow (83 → 68 draws,
  30.7 → 27.4 ms). Moving the threshold to 22 m gained nothing more.

## Animation graphs and layers (2026-11-02, #136)

- **Measure a game's own code in a project's self-test with a probe:** a
  project ROM has no perf scenes, so `--prof sample` prints nothing for it.
  Time sections with `trino_platform_n64::runtime::now_us()` in the
  scaffolded project's `n64/src/lib.rs` (`TRINO_SE_ANIM_PROBE`-style line),
  run `test n64 --project`, then re-scaffold to drop it.
- **Graph runtime cost:** `AnimGraphInstance::update` ~400 µs for a
  three-machine graph (~26 transitions), `pose()` ~110 µs: decoding `TANG`
  byte by byte, ~1 000 reads. Fine for a hero, not for 22 footballers (+11
  ms): read layers as data instead (the `animation` skill).
- **Layered draw (strider, Expansion Pak):** 1 536 µs mean over 8 paddings
  with the pose cache vs main's 1 568 — within noise; the Pak's fold drops the
  inertia and the additive layer the cache stores. A version whose `prepare`
  located every sample before its key lookup cost 1 930 µs.
- **The football template's stack sits at 60 536 B of the 61 440 B gate** on
  main: anything the match session holds by value (it's built and moved on
  the stack) has ~0.9 KB of room.

## The river at 1.2 ms (2026-10-18, #69 part 2)

How the last 9 ms came off `micro-river`, and what the tools could and couldn't see:

- **Find the RSP time per command:** drain after each streamed command
  (`trino_drain`), log model, vertices, triangles and µs, and subtract an empty drain
  (~45 µs). Fit µs = a · vertices + b · triangles + c: the water overlay was ~8.8 µs a
  surface vertex, ~3 µs a ring vertex, ~2.6 µs a triangle, ~40 µs a command. Without
  triangles (a temporary `li count, 0` in the overlay) the vertices alone remain.
- **Read `end`:** it is `trino_frame_end` plus the drain, i.e. the RSP's tail after the
  CPU. A tail as long as the RSP's whole work means the RSP never started early: rspq
  wakes an idle RSP only on `rspq_flush`.
- **An empty frame** (draws skipped, everything else the same) is the floor of a micro
  scene: 0.31 ms for `micro-river` (begin, end, camera, light, water state).
- **CPU sections:** timestamps (`now_us`) into a few static accumulators, printed per
  frame with the scene, beat a sampling profiler here: a 4 µs timer interrupt inflated
  the frame ~4× and skewed toward loops. What the accumulators found: the water texture
  re-uploaded every frame (~0.25 ms), the 46-word uncached commands (~25 µs each),
  `memcmp` on keys, cache-line fills on fresh arena memory. None of this is in the tree;
  GitHub #79 tracks making it a feature (CLI and editor).
- **Check the memo under the real run, not a perf-only ROM:** the full self-test fills
  the water memo before the perf scenes, and clearing it whole mid-frame rebuilt the
  river every frame (T&L 1.84 ms in the full run against 0.97 alone).
- **Layout again:** castle64 moved +0.3…+0.8 ms over all 8 paddings with no change to its
  draws. A six-line counter patch to the *baseline* reproduced the numbers: paddings
  don't sample the layout inside the Rust code (ADR 0013 §4). Before calling a change a
  regression, try that.

## Traces: the timeline behind the table (issue #62, ADR 0030)

The scene table is the gate; a trace says where inside the frame the time went and how
it varies frame to frame. `TRINO_ARES=docker cargo xtask test n64 --trace` builds the
zones in and writes one session per perf scene to `target/traces/n64-trace.json`
(`trace report … --session n64-hub`, Perfetto). A `--trace` ROM is another binary: its
table is printed, never gated or blessed. `build n64` also guards the I-cache:
`tessellate_joints::<false, false, false>` ≤ 16 KB (0x3f58 = 16 216 B on 2026-10-24) and no
recorder symbol without `--trace` (`check_hot_symbols`). The `profiling` skill has the
rest (PC/3DS/Web, Tracy, the editor's Profiler).

Measured with the zones on (ares, castle64 hub, 4 frames, 2026-10-24): `render`
17.5 ms/frame of which `draw` 5.5 ms over 25 calls (221 µs mean, 1.1 ms max), `begin`
4.8 ms (vsync wait), `end` 1.6 ms, `submit` 1.1 ms, `rsp queue` 0.43 ms, `2d` 0.94 ms over
10 calls, `audio` 1.3 ms. The play loop (`run n64 --trace`, 60 s of ares): 18.6 ms mean
frame, p95 19.0 ms, one 132 ms spike on the first frame.

## Comparing two engine pins on a project (2026-11-07, GitHub #139)

A project measured +18–20 % on every N64 scene after a 270-commit engine bump; the
engine's own scenes didn't move. What found it, in order of value:

1. **Over 8 paddings on both pins** before anything else (`TRINO_N64_TEXT_PAD`, the
   layout trap): it was real (+5.6 ms), not layout.
2. **A same-ROM split of the project's own code** (its draw loop against a null
   `Renderer`): unchanged, so the whole cost sat inside the renderer calls.
3. **Swap one suspect for the old one** (the old `rsp_trino.S` for the white overlay):
   identical to the µs, so not the RSP.
4. **Sample both pins with the same sampler** (`--prof sample` now works on a project's
   `TRINO_FRAME` scenes; for an old pin, port its 20 lines: a libdragon timer storing
   `C0_EPC`, symbolized with `mips64-elf-nm`), then diff µs per function scaled by each
   run's frame time. The rows that moved: the memo lookup, the per-draw counters,
   `memcpy`/`memset`, and the game's own draw loop (I-cache/D-cache side effects).
5. **Read the memo counters** (`memo_miss`, `memo_evict`, `memo_moved` in a `--trace`
   build): evictions with a still camera mean slots shared by live draws.

A bisection's per-commit "jumps" over this range were partly which draws happened to
collide in the direct-mapped memo (any change to the key or the slot hash reshuffles
them): judge the steps of a bisection over paddings and with the memo counters.

## Entity layouts: store vs AoS vs SoA (2026-12-08)

`castle64::entity_layout` (the `entity layout` step, report only) runs one gameplay
system over an `EntityStore` + side array, a 64-byte game struct array and hand-written
columns, at 22/128/512 entities: update, radius query, snapshot copy, `StateHasher`
hash, warm and with the D-cache flushed (`TRINO_ENTITY_COST:`, tabled by `test n64`).
It is ~26 KB of code (29.6 KB of heap), which the base console's self-test can't
spare, so the N64 ROM links it only with `TRINO_N64_ENTITY_LAYOUT=1` (castle64's
`entity-layout` feature; run it with `--expansion-pak on`). Ares, 4 paddings, µs per
frame at 128 entities, spread under 4 %:

- update: store 569, aos 125, soa 144; flushed D-cache: 721 / 323 / 325;
- query: 159 / 99 / 104; flushed: 305 / 205 / 157;
- snapshot copy: 4 536 (an `Entity` slot is 312 B on the N64) / 801 / 789;
- `StateHasher` over ~60 B an entity: 2 492 / 2 142 / 2 288. The byte-wise 64-bit FNV
  is the costliest part of a rollback frame here (~17 µs an entity), not the layout.

Columns beat a lean struct only on the query over one hot column (flushed: −23 %,
−48 µs at 128; −24 % at 512). Whole `Entity` slots as a game's hot data cost ~4.5× the
update. Measure a new layout question with this step before building a framework.

## The old street's walk (2027-01-02, #361): 280 to 54 ms

In the order of what paid (ares, frames 61 on; `docs/OLD_STREET.md` has the table):

- **Draw a world of long textured edges smaller.** `split_policy`'s 3 units are absolute: 1/4 scale,
  280 to 86 ms.
- **Give every material of a UV mesh a texture** (a white 4x4 I4): without one the draw is the CPU's.
  Keep UVs under 32 repeats (shift each material's UVs by whole repeats).
- **Measure per draw before cutting content:** reason, triangles in and out, µs (a `println` patch in
  `renderer.rs` on the runner, never committed). One far mesh split for fog was 20 ms; a flat
  `fill_rect` band behind the street replaced it.
- **Leave out what no camera sees** (house backs), not whole meshes into tiles: 196 small draws were
  slower than 52 big ones.
- **Per-frame uploads:** `tex_upload` in the `--trace` counters; ordering RSP draws by texture halved
  them (1 ms).
- **No gain:** snapping the camera so that its rotation stays bit for bit (`memo_miss` did not move:
  textured commands were then only reused unmoved).
- **A textured draw is moved from the memo when only its translation changed** (2027-01-02): count the
  rebuilds first (a measurement patch on the runner: textured rebuilds, their µs, the ones whose
  old entry only needed moving, frames the view turned). On the walk: 15.9 rebuilds a frame, 5.7 of
  them movable, and 59% of frames turned the camera, which no memo covers.
- **The CPU sampler on one part of the frame:** start and stop it around `update_with` only (patch
  `prof::sample` to accumulate), then take self time per function from `nm -S -C`. The walk's
  simulation was two thirds the ground's collision-mesh queries.

## Workflow for a perf change

1. Baseline and change over the same paddings: `cargo xtask perf ab --base <base>
   --control` does the worktrees, the eight paddings and the control arm (see "Code
   layout" above); `--reuse` re-reads a finished sweep's logs.
2. Fast loop first: the PC work counters (`perf_budget`, seconds) tell you whether
   the change removes work; `TRINO_PERF_MODEL` says where the time is.
3. Hold the pixels: PC goldens and `tests/golden/n64/showcase.png` byte-identical,
   unless it is a deliberate renderer change (re-bless, review, explain).
4. Judge on the scene table (all five), on identical code apart from the change.
5. Bless both baselines, quote before/after in the commit and BACKLOG, update the
   "where the time goes" section and the table above.
6. Add the trace evidence: `test n64 --trace` on both commits (each in its own
   worktree), `cargo xtask trace diff base.json branch.json --session n64-hub --json`, and
   a Perfetto screenshot of the scene that moved (`profiling` skill).
