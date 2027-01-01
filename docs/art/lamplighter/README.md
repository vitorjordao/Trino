# The lamplighter: the reference character

Epic [#405](https://github.com/vitorjordao/Trino/issues/405) adds tools, checks and skills
for character art. This page is how we know whether they help: one character, built from
the same sheet every time, seen by the same cameras, with its defects written down.

The **baseline** at the end was built before any tool of the epic existed (issue
[#387](https://github.com/vitorjordao/Trino/issues/387)). Later versions stand
beside it; its script and models are in the history (commit `a9e3b609`).

- Sheet: [`art/lamplighter/sheet.png`](../../../art/lamplighter/sheet.png), drawn by
  `tools/blender/lamplighter_sheet.py`, with its landmarks in `sheet.json`.
- Models: `assets/shared/models/lamplighter/`, built from nothing by
  `tools/blender/lamplighter.py`. Own work, no mesh from outside.
- Scene: `scenes/lamplighter.scene.ron`, one copy of the character per camera.

```
cargo xtask blender lamplighter              # the models of the three targets (needs Blender)
cargo xtask blender lamplighter --sheet      # the sheet again
cargo xtask blender lamplighter --shots      # every picture, into target/lamplighter
```

## With the base body, the standard skeleton, hair, cloth, face and texture tools, 2026-12-31

The models in `assets/` now. Same sheet, same cameras, same clips. The PC and Web model carries a
deterministic 1024×1024 texture painted by `paint_tools`, live face joints, springs, helper
joints and per-target goldens; the consoles keep vertex colors and their 18 expression cells.
Only its authors have reviewed it so far (human approval still open).

| | PC and Web | 3DS | N64 | N64, far |
|---|---|---|---|---|
| Budget (#387) | 12 000 tris, 90 joints, ≤ 2× 1024² | 1 500 tris, 32 joints, ≤ 1× 256² | 500 tris, 12 rigid parts, vertex + cells | 250 tris |
| Triangles | 11 836 | 1 464 (+ 36 face plates = 1 500) | 484 (+ 24 face plates) | 228 |
| Joints | **101**: 11 over the budget, for #396's helper joints and #398's hair and coat chains (engine cap 128) | 29 | 16 in the skeleton, 12 with a piece | 16, 12 |
| Weights per vertex | 4 | 2 | 1 | 1 |
| Textures | 1× 1024² (`sprites/lamplighter`) | vertex colors + 18 face cells | vertex colors + 18 face cells | vertex colors |
| Texture memory (vs #363 / tier cap) | PC: 0.67 MiB BC1+mips (0.13% of 512 MiB); Web: 101 KB KTX2-ETC1S / 0.67 MiB VRAM (0.35% of 192 MiB) | 26.0 KB RGBA5551 cells (0.42% of 6 MB) | 7.1 KB CI4 cells (≤ 25% of 2 KB TMEM each) | 0 B |
| Worst foot slide, walk (baseline) | 1.0 cm (0.9) | 0.2 cm (1.0) | 0.0 cm (2.8) | 0.1 cm |
| Worst foot slide, run (baseline) | 0.7 cm (0.7) | 0.6 cm (0.3) | 0.3 cm (5.6) | 0.4 cm |
| Flipped faces (`model inspect --topology`; baseline) | 0 (8 findings) | 0 (10) | 0 (2) | 0 |
| Deformation gate (`model bend --strict`) | PASS (with limits) | PASS (with limits) | PASS (with limits) | PASS (with limits) |
| N64 estimate per draw (baseline) | | | 19.9 ms (22.4) | 9.6 ms |

101 joints is over the 90-joint budget #387 proposed: 54 of the standard humanoid, 12 helpers,
21 of the face, 10 of the coat and 4 of the hair. The engine takes 128 on PC and Web.

| | PC and Web | 3DS | N64 |
|---|---|---|---|
| Whole | ![Whole, PC](tools/pc_whole.png) | ![Whole, 3DS](tools/3ds_whole.png) | ![Whole, N64](tools/n64_whole.png) |
| Face, half a metre | ![Face, half a metre, PC](tools/pc_face.png) | ![Face, half a metre, 3DS](tools/3ds_face.png) | ![Face, half a metre, N64](tools/n64_face.png) |
| Hand | ![Hand, PC](tools/pc_hand.png) | ![Hand, 3DS](tools/3ds_hand.png) | ![Hand, N64](tools/n64_hand.png) |
| Elbow bent | ![Elbow bent, PC](tools/pc_elbow.png) | ![Elbow bent, 3DS](tools/3ds_elbow.png) | ![Elbow bent, N64](tools/n64_elbow.png) |
| Back | ![Back, PC](tools/pc_back.png) | ![Back, 3DS](tools/3ds_back.png) | ![Back, N64](tools/n64_back.png) |
| Game size | ![Game size, PC](tools/pc_game.png) | ![Game size, 3DS](tools/3ds_game.png) | ![Game size, N64](tools/n64_game.png) |

Against the sheet (`ref_tools.compare`, the whole figure with hair and clothes; 1 is the same outline):

| | Front | Side | Back | Three-quarter |
|---|---|---|---|---|
| PC and Web | 0.90 | 0.88 | 0.90 | 0.90 |
| 3DS | 0.82 | 0.83 | 0.82 | 0.84 |
| N64 | 0.85 | 0.83 | 0.85 | 0.86 |

![The drawing in blue, the PC model in red, green where they meet](tools/overlay.png)

The largest differences left on the PC: hair with less volume than drawn (2 cm low, no tuft), a
collar that stands wider, a coat narrower at the hips.

**Better than the baseline:** the coat follows the legs in walk, run and sit; the N64 one has
no holes at rest and its feet stay put; hair with locks and painted strand value shifts; the strap
lies on the shoulder with leather grain and stitching; the coat has wool twill and tailored seams;
the face has soft blush, feathered lips, expressive irises and 21 live face joints; the hand has
separate fingers; the elbow has a helper bone.

A person's review of 2026-12-31 changed three things: the fingers were too long and thin (the middle
one is a third shorter now, the palm longer, the thumb closed), the nose was a 36 mm column (26 mm at
its wings, with nostrils) and the front lock floated 4 cm before the fringe (it lies on the hair).
`tools/blender/test_lamplighter_shape.py` holds the three.

**Still wrong, most visible first**
- The face at rest is blank: a flat mouth and heavy eyelids. The baseline smiles a little and is
  the friendlier of the two.
- The 3DS and the N64 have no modeled nose and mitten hands.
- The fringe's locks end in the same point, like scales. The scarf hides behind the collar.
- The boots' sole and heel are painted on the PC texture rather than modeled in geometry.
- The N64 has no strap and no bag; the baseline has both.

### Texture and memory (PC and Web, #401 / #363)

`tools/blender/lamplighter.py` unwraps every PC/Web piece into one 1024×1024 atlas
(`assets/shared/sprites/lamplighter/lamplighter.png`, deterministic across runs, `mipmaps = true`)
using `paint_tools.atlas` (base density 314.3 px/m; face 691.5 px/m, worst stretch 1.376, mean
1.049; lips 817.2 px/m; 54.1% waste) and paints it by rule in the sheet's palette: fine wool twill
and ray-snapped tailored seams on the coat, pebbled leather grain and saddle-stitching on the
belt, strap, bag and boots (with sole and welt stitching), crisp golden trim and brass buttons,
soft cheek blush and feathered lip color, iris limbal rings, and directional hair strands. Vertex
colors on `lamplighter.glb` are white so manifest `ao` modulates the texture cleanly.

Measured with `cargo xtask texture inspect sprites/lamplighter` (plus the 18 console face cells
below) against issue [#363](https://github.com/vitorjordao/Trino/issues/363)'s proposed budgets
(`max_texture = 1024`, `texture_budget_mb = { pc = 512, web = 192 }`, full mip chain = ×1.33):

| Target | Character textures used | Format & PSNR | Base / download bytes | VRAM with mips vs budget |
|---|---|---|---|---|
| PC | `sprites/lamplighter` (1024×1024) | `BC1`, 43.9 dB (`auto`) | 524 288 B (0.50 MiB) | 0.67 MiB (0.13% of #363's 512 MiB) |
| Web | `sprites/lamplighter` (1024×1024) | `KTX2-ETC1S`, 35.3 dB (`auto`) | 103 592 B (101 KB download) | 0.67 MiB transcoded (0.35% of #363's 192 MiB) |
| 3DS | 18 face cells only (`lamplighter` is an 8×8 128 B unused placeholder) | `RGBA5551`, 44.2–45.5 dB | 26 624 B (26.0 KB) | 0.42% of 6 MB texture RAM |
| N64 | 18 face cells only (`lamplighter` is a 4×4 40 B unused placeholder) | `CI4`, 44.2–45.5 dB | 7 232 B (7.1 KB) | ≤ 25% of 2 KB TMEM per cell |

Consoles keep their per-part vertex colors: baking the PC texture down with `paint_tools.to_vertex`
lost detail on 528/1 464 triangles on the 3DS (mean error 19.7/255) and 193/484 on the N64
(21.8/255) where coarse geometry merges coat, strap and shirt edges, so the per-part vertex rules
read cleaner at console resolution.

### Goldens per target (#387)

`xtask/tests/lamplighter_goldens.rs` renders `scenes/lamplighter.scene.ron` from `cam_whole` and
`cam_face` on the PC native profile (`640×360`), the 3DS profile (`400×240`) and the N64 profile
(`320×240`), checking them against `tests/golden/pc/lamplighter_*.png` with `Tolerance::DRIVERS`
(GPU-gated like the other scene goldens). **The N64 and 3DS goldens are the PC renderer's
versions of the console looks (`SimProfile::N64` and `SimProfile::N3ds`), not ares or Azahar
emulator frames.**


### Face, springs and helpers (PC and Web)

`assets/art/lamplighter.face.ron` (written by `lamplighter.py`), the `springs`, `colliders` and
`humanoid_helpers` of `[models.lamplighter]`. The 14 expressions, by `cargo xtask face shot
lamplighter --sheet`:

![The lamplighter's expressions](tools/face.png)

The coat clears both upper and lower legs across all five clips and 120 crossfades (`cargo xtask
model bend --pair cloth_coat_*:leftUpperLeg ...`): worst **1.2 mm** on PC (`walk` at 0.60 s;
`idle` 0.7 mm, `run` 0.9 mm, `reach` 1.1 mm, `sit` 0.7 mm, lower legs 0.0 mm) and **0.0 mm** on
3DS, gated by `xtask/tests/model_bend.rs::lamplighter_coat_clears_legs_through_clips_and_crossfades`.
With springs on, it swings 4.4 cm when the character starts to run (`xtask/tests/lamplighter_alive.rs`).

### Console faces (N64 and 3DS)

On the N64 and the 3DS, `draw_face_cells` swaps 18 deterministic cell drawings (8 eye cells at
32×32, 10 mouth cells at 32×16, quantized to ≤ 15 opaque colors + cutout from `sheet.json`) across
two curved plates (`models/lamplighter_face_eyes`, `models/lamplighter_face_mouth`, `platforms =
["n64", "3ds"]`, all in `groups = ["lamplighter"]` so boot RAM stays untouched). Each console tier
conforms its plates directly onto its own low-poly head mesh (`assets/shared/` for the 3DS: 24 + 12
tris; `assets/n64/` override for the N64: 16 + 8 tris).

| Target | `TFAC` blob | Plates (eyes + mouth) | Cell format & PSNR (`texture inspect`) | 18 cells total |
|---|---|---|---|---|
| N64 | 288 B | 16 + 8 tris (552 + 364 B + UVs) | `CI4`, 44.2–45.5 dB, ≤ 25% of 2 KB TMEM | 7 232 B (7.1 KB) |
| 3DS | 288 B | 24 + 12 tris (956 + 632 B) | `RGBA5551`, 44.2–45.5 dB (0.42% of 6 MB; `ETC1A4` dropped to 32 dB on 1-px highlights/teeth) | 26 624 B (26.0 KB) |

**Why the painted quads were removed:** keeping painted eyes/brows/mouth in the console bodies
forces opaque plates to float far enough in front to avoid z-fighting on the N64's 16-bit depth
buffer at 6–12 m (where one Z step reaches ~11 mm at 12 m) and introduces a visible Gouraud-lit
skin patch edge up close. Removing the 14 painted face triangles from `lamplighter_3ds` and
`lamplighter_n64` lets transparent cutout plates hug the real head mesh (4–5.5 mm clearance) with
seamless Gouraud-shaded skin around every feature; `scenes/lamplighter.scene.ron` attaches the
plates as platform-gated child entities (`pc: Some((disabled: true))`) using each plate's default
neutral texture.

N64 (`cargo xtask face shot lamplighter --platform n64 --sheet`) and 3DS (`--platform 3ds --sheet`):

![The lamplighter's expressions on the N64](tools/face_n64.png)
![The lamplighter's expressions on the 3DS](tools/face_3ds.png)

## Baseline, 2026-12-30

Made by an AI agent (Claude Opus 5.6) from the sheet, with the repository as it was and
nothing from the epic: 8 rounds of build and look, 52 minutes. It had one unfair help: it
read the script that draws the sheet, so its body sections and colors are exact.

| | PC and Web | 3DS | N64 |
|---|---|---|---|
| Budget | 12 000 triangles, 90 joints | 1 500 triangles, 32 joints | 500 triangles, 12 rigid parts |
| Triangles | 11 348 | 1 499 | 500 |
| Joints | 85 | 31 | 12 |
| Weights per vertex | 4 | 2 | 1 |
| Baked size | 362 KB | 67 KB | 29 KB |
| Worst foot slide, walk | 0.9 cm | 1.0 cm | 2.8 cm (limit 2.0) |
| Worst foot slide, run | 0.7 cm | 0.3 cm | 5.6 cm (limit 2.0) |
| N64 estimate per draw | | | 22.4 ms, 67 % of a 30 fps frame |

Figures from `cargo xtask model inspect models/lamplighter[_3ds|_n64] --anim`. Clips: idle,
walk, run, reach and sit everywhere; blink, speak and frown on the PC and the 3DS. There is
no far N64 model (the issue asks for 250 triangles) and no texture on any target.

| | PC and Web | 3DS | N64 |
|---|---|---|---|
| Whole | ![Whole, PC](baseline/pc_whole.png) | ![Whole, 3DS](baseline/3ds_whole.png) | ![Whole, N64](baseline/n64_whole.png) |
| Face, half a metre | ![Face, half a metre, PC](baseline/pc_face.png) | ![Face, half a metre, 3DS](baseline/3ds_face.png) | ![Face, half a metre, N64](baseline/n64_face.png) |
| Hand | ![Hand, PC](baseline/pc_hand.png) | ![Hand, 3DS](baseline/3ds_hand.png) | ![Hand, N64](baseline/n64_hand.png) |
| Elbow bent | ![Elbow bent, PC](baseline/pc_elbow.png) | ![Elbow bent, 3DS](baseline/3ds_elbow.png) | ![Elbow bent, N64](baseline/n64_elbow.png) |
| Back | ![Back, PC](baseline/pc_back.png) | ![Back, 3DS](baseline/3ds_back.png) | ![Back, N64](baseline/n64_back.png) |
| Game size | ![Game size, PC](baseline/pc_game.png) | ![Game size, 3DS](baseline/3ds_game.png) | ![Game size, N64](baseline/n64_game.png) |
| Side of the head | ![Side of the head, PC](baseline/pc_ears.png) | ![Side of the head, 3DS](baseline/3ds_ears.png) | ![Side of the head, N64](baseline/n64_ears.png) |
| Run | ![Run, PC](baseline/pc_run.png) | ![Run, 3DS](baseline/3ds_run.png) | ![Run, N64](baseline/n64_run.png) |
| Sit | ![Sit, PC](baseline/pc_sit.png) | ![Sit, 3DS](baseline/3ds_sit.png) | ![Sit, N64](baseline/n64_sit.png) |

### What is wrong with it, most visible first

**N64**
- Coat: the background shows between its edge and the trousers; a gap opens at the back of
  the waist in the run; seated, trousers and trim come through it.
- Elbow: the bent forearm is a separate box that sticks out past the cuff.
- Shoulders: a spike or a notch on top of the sleeves in walk, run and sit.
- Hair: a cap, with a skin-colored hole on the right; the loose lock floats off the forehead.
- Face: the nose is a flat wedge, there are no ears, and it can neither blink nor speak.
- Hand: a pointed mitten with a spike for a thumb. The strap stops in mid-chest.

**3DS**
- Head: the right ear doesn't show and the left one is a slab; flat rectangles for eyes; the
  brows stick out in profile.
- Hand: a pointed mitten. Shoulders: puffed, with visible corners.
- Sit: the front of the coat sticks out beside the knee like a stiff wing.

**PC and Web**
- Coat: a stiff bell in walk and run, with no folds and no lag; the back is flat.
- Hair: a smooth helmet behind, thick slabs with gaps in front, a faceted outline.
- Head: a boxy nose with a hard crease, plain ears, square creases round the eyes. In
  `speak` the mouth is one dark hole.
- Hand: no nails or knuckles, fingers almost fused, the thumb always out.
- Elbow and shoulder: a clean bend with no bone in it; the cloth pinches at the armpits.
- Legs: the crotch is a separate bowl; the boots are tubes with no sole or heel.
- Walk and run: correct and stiff, the front hand held out as if for a handshake.

### What cost the time

- Torn shoulders, flipped faces and cloth going through legs took most of the rounds. No
  tool reported any of them: each one was found by looking at a render.
- `scene shot` draws every clip at its first frame, so motion had to be judged in Blender.
- `model inspect` calls the PC model a "rigid skeleton" and doesn't say it has 4 weights.
- The description of the `blender-asset` skill says 32 joints; that the PC and the Web take
  128 is only inside.

## The toon look, not on by default (#400)

![plain and toon at 1080p](tools/toon_compare.png)

Left: the shipped look. Right: bands of light and an outline
(`cargo xtask blender lamplighter` with `--sphere-normals --toon-attrs`, a two-color ramp). It
would be this author's pick for a close camera: the coat's folds and the face read better. The
default stays plain until a person chooses.

![the cheek under eight lights](tools/cheek_shadow.png)

The toon ramp under eight lights around the head, 45 degrees apart. Top: the head's own normals,
whose shadow breaks into two pieces at 0, 90 and 270 degrees. Bottom: a sphere's normals on the
face, one edge at every light.

The outline with an arm out, 1080p, asked for 4 px: its median is 4 px at 2, 4, 8, 14 and 20 m.
Around the silhouette, measured across the line (10th to 90th percentile), it goes from 3 to 5 px
at 2 and 4 m, to 7 px at 8 m and to 8 px at 14 and 20 m, where gaps narrower than the line
(fingers, the strap) close. `access::Outline` beside it goes from 1 to 11 px at 2 m: it grows from
one point, so an arm held out gets it on one side only.

## Cutout hair vs. solid locks (#398)

Measured on PC at 1920×1080 (`SimProfile::Native`, 4× MSAA, GPU T&L, `QualitySettings::HIGH`,
240 measured frames after 40 warmup frames) on `hair_tools.hair(..., "short", tier="full", seed=1)`
with a 256×256 4-column strand atlas (60.4% opaque, `alpha_cutoff = 0.5`, double-sided) against the
same style as solid locks (`xtask/tests/pc_tnl_bench.rs::cutout_hair_cost`, AMD Radeon Graphics
RADV RENOIR, Vulkan `TIMESTAMP_QUERY`):

| Kind | Distance | Triangles | GPU median (µs) | GPU p95 (µs) | Wall avg (ms) | Wall p99 (ms) | Covered px |
|---|---:|---:|---:|---:|---:|---:|---:|
| Solid locks | 0.5 m | 1 864 | 3 676 | 5 015 | 4.392 | 6.591 | 329 886 |
| Cutout cards (`alpha_cutoff = 0.5`) | 0.5 m | 1 624 | 3 992 | 5 031 | 4.628 | 6.308 | 366 538 |
| Solid locks | 10.0 m | 1 864 | 2 259 | 3 453 | 2.789 | 4.161 | 735 |
| Cutout cards (`alpha_cutoff = 0.5`) | 10.0 m | 1 624 | 2 093 | 3 245 | 2.688 | 4.549 | 805 |

At 0.5 m (close portrait, ~330–367k covered pixels), cutout cards add **+316 µs (+8.6% GPU,
+0.24 ms wall)** over solid locks due to layered overdraw and `discard` disabling early-Z. At 10 m
(game camera, ~735–805 covered pixels), both are within noise (~2.1–2.3 ms GPU frame). **WebGL2:**
not measured (`cargo xtask test web`'s Playwright harness runs `?selftest` and `?replay=` verdicts
and goldens without a per-draw WebGL2 frame timing hook).
