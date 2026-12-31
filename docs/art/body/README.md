# Base body: five builds across three tiers (Issue #394)

`tools/blender/body_tools.py` generates a quad humanoid base body and six standalone parts
(`hand`, `arm`, `leg`, `foot`, `torso`, `head`) from one proportion table (`proportions(build)`)
across three detail tiers:

- **`full`** (PC and Web): `6 036` triangles, `100%` quads, 3 rings per bending joint, 5 modeled
  fingers, eyes/mouth/ears, `66` joints (`54` humanoid + `12` helpers), `4` weights/vertex.
- **`low`** (3DS): `1 104` triangles, `100%` quads, 2 rings per bending joint, mitten hands,
  `21` joints, `2` weights/vertex.
- **`parts`** (N64): `348` triangles (`<= 350`), `15` closed rigid pieces with hidden ends,
  `16` joints, `1` weight/vertex.

Every figure below is measured on Blender 5.2 LTS with `topo_check.py` (#392), baked and checked
with `cargo xtask model inspect --topology` (#392), and deformed through the standard humanoid
range of motion (`crates/asset-pipeline/src/bend/humanoid.rom.ron`, #393) using `rig_tools.py`
weights (#395) and `humanoid_helpers = true` on `full`. The limits in these tables are gated by
`xtask/tests/art_tools.rs::base_body_five_builds_hold_table_limits` (`#[ignore = "needs Blender"]`).

## Whole body: five builds × three tiers

| Build | Tier | Profile | Tris | Blender `topo_check` (#392) | `model inspect --topology` (#392) | `model bend --range` (#393 + #395) |
|---|---|---|---:|---|---|---|
| `adult` (1.70 m, 6.8 h) | `full` | `bends` | 6 036 | 5 known findings (`palm_l` 6-pole, `left/rightUpperArm` 2 loops, `leftUpperLeg` crotch 5-poles, `density`); 0 open, 0.00 mm sym | 2 `islands` (eyeballs), 2 `slivers` (face corners); 0 open, 0 non-manifold | `min_w=0.350`, `min_a=0.336`, `max_flip=65`, `max_bad=21`, `tear=0.0 mm` |
| `slim` (1.68 m, 7.2 h) | `full` | `bends` | 6 036 | 5 known findings (same as `adult`); 0 open, 0.00 mm sym | 2 `islands`, 2 `slivers`; 0 open, 0 non-manifold | `min_w=0.360`, `min_a=0.345`, `max_flip=65`, `max_bad=21`, `tear=0.0 mm` |
| `heroic` (1.92 m, 7.9 h) | `full` | `bends` | 6 036 | 3 known findings (`palm_l` 6-pole, `leftUpperLeg` 5-poles, `density`; shoulders pass 3 loops); 0 open, 0.00 mm sym | 2 `islands`, 2 `slivers`; 0 open, 0 non-manifold | `min_w=0.341`, `min_a=0.327`, `max_flip=65`, `max_bad=21`, `tear=0.0 mm` |
| `child` (1.15 m, 5.2 h) | `full` | `bends` | 6 036 | 5 known findings (same as `adult`); 0 open, 0.00 mm sym | 2 `islands`, 2 `slivers`; 0 open, 0 non-manifold | `min_w=0.369`, `min_a=0.357`, `max_flip=66`, `max_bad=21`, `tear=0.0 mm` |
| `chibi` (0.95 m, 3.0 h) | `full` | `bends` | 6 036 | 3 known findings (`palm_l` 6-pole, `leftUpperLeg` 5-poles, `density`; shoulders pass 3 loops); 0 open, 0.00 mm sym | 2 `islands`, 4 `slivers` (2 face + 2 compact foot); 0 open, 0 non-manifold | `min_w=0.369`, `min_a=0.360`, `max_flip=65`, `max_bad=21`, `tear=0.0 mm` |
| `adult` | `low` | `bends` | 1 104 | 4 known findings (`left/rightToes` 1 loop, `leftUpperLeg` 5-poles, `density`); 0 open, 0.00 mm sym | **PASS** (0 findings) | `min_w=0.522`, `min_a=0.378`, `max_flip=6`, `max_bad=3`, `tear=0.0 mm` |
| `slim` | `low` | `bends` | 1 104 | 4 known findings (same as `adult`); 0 open, 0.00 mm sym | **PASS** (0 findings) | `min_w=0.523`, `min_a=0.377`, `max_flip=6`, `max_bad=4`, `tear=0.0 mm` |
| `heroic` | `low` | `bends` | 1 104 | 4 known findings (same as `adult`); 0 open, 0.00 mm sym | **PASS** (0 findings) | `min_w=0.603`, `min_a=0.378`, `max_flip=6`, `max_bad=4`, `tear=0.0 mm` |
| `child` | `low` | `bends` | 1 104 | 4 known findings (same as `adult`); 0 open, 0.00 mm sym | **PASS** (0 findings) | `min_w=0.522`, `min_a=0.377`, `max_flip=6`, `max_bad=4`, `tear=0.0 mm` |
| `chibi` | `low` | `bends` | 1 104 | 4 known findings (same as `adult`); 0 open, 0.00 mm sym | **PASS** (0 findings) | `min_w=0.625`, `min_a=0.379`, `max_flip=6`, `max_bad=8`, `tear=0.0 mm` |
| `adult` | `parts` | `rigid` | 348 | **PASS** (0 errors across all 15 pieces) | **PASS** (0 findings) | **PASS** (`min_w=1.000`, `min_a=1.000`, `flip=0`, `bad=0`, `tear=0.0 mm`) |
| `slim` | `parts` | `rigid` | 348 | **PASS** (0 errors across all 15 pieces) | **PASS** (0 findings) | **PASS** (`min_w=1.000`, `min_a=1.000`, `flip=0`, `bad=0`, `tear=0.0 mm`) |
| `heroic` | `parts` | `rigid` | 348 | **PASS** (0 errors across all 15 pieces) | **PASS** (0 findings) | **PASS** (`min_w=1.000`, `min_a=1.000`, `flip=0`, `bad=0`, `tear=0.0 mm`) |
| `child` | `parts` | `rigid` | 348 | **PASS** (0 errors across all 15 pieces) | **PASS** (0 findings) | **PASS** (`min_w=1.000`, `min_a=1.000`, `flip=0`, `bad=0`, `tear=0.0 mm`) |
| `chibi` | `parts` | `rigid` | 348 | **PASS** (0 errors across all 15 pieces) | **PASS** (0 findings) | **PASS** (`min_w=1.000`, `min_a=1.000`, `flip=0`, `bad=0`, `tear=0.0 mm`) |

## Standalone parts: all five builds (`full` and `low`)

Each part is extracted with `body_tools.part(name, t, tier)` (single-side parts on `side="l"`, so
X-mirror symmetry is checked on `torso`, `head` and the joined body). Border counts match
`body_tools.BORDERS[tier]` on every build (`full`: neck 24, shoulder 12, wrist 12, hip 16,
ankle 16; `low`: neck 12, shoulder 6, wrist 6, hip 8, ankle 8).

| Part | Tier | Contract open borders | Blender `topo_check` (all 5 builds) | `model inspect --topology` (all 5 builds) |
|---|---|---|---|---|
| `hand` | `full` | 1 (`wrist=12`) | `poles_ratio` (15.8%), `poles_high_valence` (2 thumb-root 6-poles), `density` | 1 `open-borders` (wrist); 0 non-manifold, 0 slivers |
| `arm` | `full` | 2 (`shoulder=12`, `wrist=12`) | `joint_loops` (`leftUpperArm` 2 loops on adult/slim), `density` | 2 `open-borders`; 0 non-manifold, 0 slivers |
| `leg` | `full` | 2 (`hip=16`, `ankle=16`) | `joint_loops` (`leftUpperLeg` missing torso half when detached), `density` | 2 `open-borders`; 0 non-manifold, 0 slivers |
| `foot` | `full` | 1 (`ankle=16`) | `density` only | 1 `open-borders` (+ 1 `slivers` on `chibi`); 0 non-manifold |
| `torso` | `full` | 5 (`neck=24`, 2×`shoulder=12`, 2×`hip=16`) | **PASS** on adult/heroic/child/chibi; `density` (`crotch`) on `slim` | 5 `open-borders`; 0 non-manifold, 0 slivers |
| `head` | `full` | 1 (`neck=24`) | `density` (`mouth_ring`) only; 0.00 mm sym | 1 `open-borders`, 2 `islands` (eyeballs), 2 `slivers` |
| `hand` | `low` | 1 (`wrist=6`) | `poles_ratio` (37.5%), `density` | 1 `open-borders`; 0 non-manifold, 0 slivers |
| `arm` | `low` | 2 (`shoulder=6`, `wrist=6`) | `density` only | 2 `open-borders`; 0 non-manifold, 0 slivers |
| `leg` | `low` | 2 (`hip=8`, `ankle=8`) | `joint_loops` (`leftUpperLeg` missing torso half when detached), `density` | 2 `open-borders`; 0 non-manifold, 0 slivers |
| `foot` | `low` | 1 (`ankle=8`) | `joint_loops` (`leftToes` 1 ring), `density` | 1 `open-borders`; 0 non-manifold, 0 slivers |
| `torso` | `low` | 5 (`neck=12`, 2×`shoulder=6`, 2×`hip=8`) | `density` (`crotch`) only; 0.00 mm sym | 5 `open-borders`; 0 non-manifold, 0 slivers |
| `head` | `low` | 1 (`neck=12`) | `density` only; 0.00 mm sym | 1 `open-borders`; 0 non-manifold, 0 slivers |

## Limits not met and why

Every relaxed limit above is deliberate or a known base-topology trade-off:

1. **`poles_high_valence` (`palm_l`, 4 vertices of valence 6 on `full`):** two 6-edge vertices at
   the root of each thumb where the thumb cylinder bridges into the palm grid (same `KNOWN` item
   tracked in `tools/blender/smoke_body.py`).
2. **`poles_forbidden` (`leftUpperLeg`, valence-5 poles on `full` and `low`):** the two leg tubes
   join the torso pelvis at 5-edge crotch poles inside the hip joint's search radius (`KNOWN` in
   `smoke_body.py`).
3. **`joint_loops` on `full` shoulders (`adult`, `slim`, `child`) and `low` toes (all builds):**
   the shoulder joint's 3rd ring sits just outside the fixed search band on narrower builds, and
   the `low` (3DS) mitten foot bends toes on 1 ring (`KNOWN` in `smoke_body.py`). Standalone `leg`
   also lacks the torso half of the hip loop until joined.
4. **`density` (`> 2.0x` adjacent face area ratio):** small anatomical features (eyelids, lips,
   fingers, toes) intentionally carry denser loops than the torso and shins (open `#392` limit
   noted in `smoke_body.py`).
5. **`islands` (2 eyeballs) and `slivers` (2–4 triangles) in `model inspect --topology` on `full`:**
   `eyeball_l` and `eyeball_r` are separate spheres so eye joints rotate cleanly; the inner
   eyelid/mouth-bag corners (and `chibi`'s compressed 3-head foot) contain 2–4 acute corner
   triangles. `low` and `parts` pass `model inspect --topology` with zero findings on all 5 builds.
6. **`open-borders` on standalone `part()` exports:** standalone parts deliberately leave their
   `BORDERS[tier]` attachment rings open so parts join without triangles; capping (`wrap_tools.cap_part`)
   or joining (`body()`) closes them completely (`0` open borders on the whole body).
7. **`model bend --range` width/area on `full` and `low` (150° elbow, 140° knee):** linear blend
   skinning's analytic floor is `cos(150°/2) = 0.26` at the elbow and `cos(140°/2) = 0.34` at the
   knee, both below #393's default `0.50` width / `0.40` area limits. With `humanoid_helpers = true`,
   `full` holds `min_w >= 0.34` and `min_a >= 0.32` across all five builds (and passes `0.50`
   through 130° at the elbow, see `crates/asset-pipeline/tests/helpers.rs`). `low` (3DS, 2 weights,
   no helper joints) keeps `min_w >= 0.52` and `min_a >= 0.37` (140° knee sits at `0.38` area);
   `parts` (N64) keeps `1.000` with zero failures.
8. **`model bend --range` folded/stretched crease triangles on `full` and `low`:** `left_fist` /
   `right_fist` (95° multi-finger curl) folds up to `66` tight inner-knuckle triangles (`21`
   squashed/stretched) on `full`, and extreme ROM angles (`150°` elbow, `140°` knee, `110°` hip /
   shoulder) fold up to `12` (`full`) / `6` (`low`) inner-crease triangles (`max_bad <= 8` on
   `chibi/low`). Seams never tear (`0.0 mm` across all 5 builds and all 3 tiers).
