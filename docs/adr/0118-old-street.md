# ADR 0118: The old street — one reference place for the environment art

Status: accepted (January 2027). Issue #361, epic #381. No format changes.

## Context

"Can Trino do this level of work?" needs a place to answer it: a wall of stones seen from a
metre, a roof edge against the sky, a door between a street and a room. castle64 and the
showcase are low-poly on purpose and Solid Eleven is a stadium. The place is built first with
the engine as it was before the epic, photographed, and photographed again as each issue lands.
[OLD_STREET.md](../OLD_STREET.md) has the pictures and the numbers.

## Decisions

### 1. One scene file, and nobody edits it for a feature's sake

`scenes/old-street.scene.ron` is the only scene. The consoles draw it through `platforms`: the
houses' parts, the dressing and the street's pieces are disabled there, and one light model per
house and per stretch of street takes their place. The six cameras are entities (`street`,
`wall`, `roof`, `threshold`, `inside`, `birdseye`) and do not move: a picture from before and one
from after must lie on each other. An issue of the epic may replace what a part is made of; it
may not move a house or a camera to look better.

### 2. A kit, not a model

`tools/blender/old_street_kit.py` has one function per part, one `.glb` each. Footprint 3 m, snap
1.5 m, a storey 3 m, a foundation 4 m deep so that a house can stand on a slope. Each part has
its `snap.<type>` empties at its joins (ADR 0057), because #370 turns these files into
`kits/old_street.kit.ron`. `old_street_layout.py` says where things stand, `old_street_scene.py`
writes the prefabs and the scene, and the numbers in all three are seeded from whole numbers:
two runs write the same bytes.

### 3. The whole set of each texture stays in the repository

Seven sets from Poly Haven (CC0) keep color, OpenGL normal, roughness, occlusion and height, so
that #365 to #369 compare against the same masters. The manifest names what something reads (the
colors at first, the normal, occlusion-roughness-metalness and height maps since the surfaces
came): a map that nothing reads is not baked. `tools/old_street_textures.py` fetches them, holds each to its
SHA-256 and resizes them. Color 1024 (timber, grass: 512), normal and height 512, roughness and
occlusion 256. The colors have 64 each, in a palette without dither (36 dB for the brick, two thirds
of the size of 256 colors).

### 4. Everything is in one asset group

`groups = ["old_street"]`, and the scene requires it: no game, console image or self-test loads
it at boot. On the PC its bundle is stored without compression, because packing it took 15 s of
CPU at every change of a model. The price is disk: a PC bake folder holds the street twice, 72.7 MB in
loose files and 72.7 MB in the bundle (23.2 MB with LZ4). Projects scaffolded from the engine's demos
do not get the group.

The demo ROM and `.3dsx` that `release.yml` publishes hold every group, this one too (§ Cost): the
console build has no way to leave a group out today (only `package --profile` has one).

### 5. Budgets

Those of #361 stay as they were written; the baseline says where the street stood when it was first
built, and [OLD_STREET.md](../OLD_STREET.md) has what it measures now.

| Street view | Budget | Baseline |
|---|---|---|
| PC, 1080p High, integrated GPU | 16.6 ms, 300 draw calls, 128 MiB of textures | **36.9 ms** (GPU 29.9), 270, 5.8 MiB |
| WebGL2, Medium | 16.6 ms, 300 draw calls | not measured |
| 3DS | 33 ms, 60 draws | not measured, 47 |
| N64 with the Pak | 50 ms, 60 draws | **about 260 ms** (`scene budget`'s estimate), 47 |

- The draw calls are held by the golden test. The times are not gated: the baseline was about twice
  over on the PC, and a gate that starts red says nothing.
- The base N64 has the memory (387 KB of 1.8 MB). The Expansion Pak is not needed to hold the scene, and
  does not make it faster.
- Fewer triangles alone do not meet the PC's budget. Of the street view's 29.9 ms of GPU, 4x MSAA is 12.8
  (5.8 of them in the ambient occlusion, which then read the multisampled depth: #310, ADR 0137), and what is left at
  96x54 pixels, mostly the triangles, is 3.7. The page has the time by pass.

### 6. Its pictures are blessed at the merge, once for a batch of work

The goldens are binary files, and every feature the street adopts moves them. Two branches that bless
them can't be merged, only redone. So a branch that adopts a feature leaves `tests/golden/pc/old_street_*`
and `docs/media/old-street/` as they are and says in its pull request what it changed in the picture;
whoever merges a batch blesses once, looks, and photographs the page again.

### 7. What the harness draws

`xtask/tests/old_street_shots.rs` draws a frame the way the scene player does: blocks and mip
chains, 4x MSAA on the High preset, cells and portals, local lights, a material per range.
`cargo xtask scene shot` draws every cell unless it is given a `--camera`, with no mip chain and no MSAA, so its picture of this
scene is not the reference. The N64 and 3DS pictures of the street are the PC renderer's console
looks, not ares or Azahar frames. What runs in those emulators is the walk into house A
(`examples/old-street`, a build of its own): its recording replays to the PC's state hashes in
ares, which CI repeats, and in Azahar, run by hand. No golden frame of it is kept on either.

### 8. What the street's budget settled (wave A of #381, 2027-01-02)

Each feature was measured alone, and [OLD_STREET.md](../OLD_STREET.md) has the tables.

- The ground, the far ring and the sky are drawn with `order: 1`: `threshold` goes from 3.03 to
  2.00 fragments a pixel and from 22.3 to 17.4 ms of GPU.
- The sun has three cascades at 1024 and AO runs at `Low`: together they cost no more than the old
  2048 map with AO at its default, and the shut door no longer leaks light.
- The marks have `order: 1` over the fallen leaves: sorted among each other by distance, the two
  textures took 400 draws instead of 286.
- Broken edges (`relief_edges`) are for two corners a walker passes, at one division; not for the
  kit: every part at two divisions would make the street 2.66 million triangles.
- House A's stone marches its parallax 16 steps from 5 to 9 m without its own shadow. Fewer steps
  did not bring `wall` to 16.6 ms; a shader without what the stone doesn't use did (the next point). It is
  the only depth the joints have.
- Still over 16.6 ms: `street`, by 2.3 ms (#450). `wall`, `threshold` and `inside` are inside since the
  plain march (ADR 0122 §12).

## Cost

- **Repository:** 12.5 MB at the baseline, 13.6 MB after wave A, of the 14 MB the street may take; 3.8 MB of goldens
  and pictures, the baseline's kept smaller.
- **Bakes:** the group's share of a clean PC bake is 26 s of CPU, of a clean Web bake 83 s
  (`KTX2-ETC1S` with mip chains), at the dev profile's optimization. It was 256 s on the PC with `ETC1`
  for the 3DS: the PC encodes that preview from its own 1024 master, so the 3DS gets `RGB565`.
- **Consoles:** nothing at boot, no code in any image. The demo images of `release.yml` grow: the
  ROM by 60 KB, to 2.26 MB, and the `.3dsx` by 490 KB, to 2.50 MB (CI's 3DS job with and without the street).
- **Tests:** the ones that bake the engine's assets do it once for each binary and without this
  group (`xtask/tests/support/engine_assets.rs`). `engine_checks` went from 534 s of CPU to 31 with it.
  The editor's tests open copies of one baked project without it (`ui_tests::engine_content`): a short one
  cost 16 s of CPU before the street, 53 with it, and 12 now.
- **CI:** one test that is not ignored, 46 s on a software adapter (this machine, busy), after
  the bakes it shares with `scene shot`.

## Alternatives

- **Per-house models instead of parts.** Fewer draws today, but nothing for #370 to start from,
  and a wall could not change in one place.
- **Hand-made levels of detail now.** The order of the epic depends on what the street costs
  without them; #378 measures against this.
- **A second scene for the consoles.** Two files drift apart, and "the same place" would be a
  claim instead of a file.

## A feature's time in a browser

The ADRs of this epic give what their feature costs in WebGL2. Those times are of 2027-01-02:
Chromium 153, WebGL2 over ANGLE's Vulkan, a Radeon Renoir iGPU, 1920 × 1080, the GPU time of each
frame by a timer query, the feature off and on alternated in one page over four rounds of 40
frames. The GPU's clock was not pinned (400 to 1600 MHz sampled), so a difference under about
0.3 ms says nothing.
