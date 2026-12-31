# Character-Art Skill Trials (Issue #388)

Blind trial of `.agents/skills/character-art/` and `.agents/skills/blender-asset/` using
only those skills, `art/lamplighter/sheet.{png,json}`, and low-level quad primitives
(`Quads`, bridges, `reduce3`, `cap`, `_tube`) — without calling `body_tools.body`,
`part`, or `body_quads` and without reading `body_tools.py`'s hand implementation.

## Run summary

| Run | Subject | Orientation | Rounds | First failure | Triangles (quads) | `model inspect --topology --strict --profile bends` | `model bend` (PC, 4w) | Blender build + render |
|---|---|---|---:|---|---:|---|---|---:|
| Trial A, Run 1 | Left hand & forearm (5 fingers, PC) | Horizontal (`+X`) | 1 (prior session; verified here) | `topo_check`: `symmetry` (single-sided), `poles_ratio` 13.2 % (> 10 %), `density` 5.17x | 964 (482, 100 % quads) | **PASS** (closed, 1 island, 0 slivers) | **PASS** (4/4: `left_fist` 95°, `leftHand` 70°, `leftLowerArm` 150°, `left_arm_twist` 85°; 0 bad tris) | 1.32 s |
| Trial A, Run 2 | Left hand & forearm (5 fingers, PC, independent rebuild) | Hanging (`-Z`) | 2 (1 prior + 1 fix here) | `model bend` `left_fist` 95° failed with 1 squashed triangle at finger MCP crease (`fits_to_deg: 71°`) | 988 (494, 100 % quads) | **PASS** (closed, 1 island, 0 slivers) | **PASS** (4/4: `left_fist` 95°, `leftHand` -70°, `leftLowerArm` 150°, `left_arm_twist` 85°; 0 bad tris) | 1.21 s |
| Trial B | Four-legged animal (dog) front leg & shoulder (PC) | Horizontal trunk (`Y`), leg down (`-Z`) | 8 | Round 1: `model inspect` caught 1 paw-sole sliver (0.35°) from `< 1 cm` clamping; `model bend` had no quadruped ROM and `trot_test` folded the shoulder hole (`3 bad`). Rounds 2–7 fixed shoulder armpit clearance, elbow rest-bend range (+80° on top of ~38° standing bend), and scapula ribcage blend. | 696 (348, 100 % quads) | **PASS** (closed, 1 island, 0 slivers, `min y 0.000`) | **PASS** with [`quadruped.rom.ron`](scripts/quadruped.rom.ron) (6/6: `scapula_l` -15..20°, `upper_arm_l` 45°, `forearm_l` 80°, `pastern_l` -85°, `paw_l` 45°, `left_leg_tuck` 75°; 0 bad tris) | 1.15 s |

## Trial A — Left hand and forearm (twice from nothing)

### Run 1 ([`scripts/trial_a_run1.py`](scripts/trial_a_run1.py))

![Trial A Run 1 — 4 views shaded and wireframe](trial_a_run1.png)

![Trial A Run 1 — bend sheet on PC](trial_a_run1_bend.png)

- **Numbers:** 484 verts, 482 quads (964 tris, 100 % quads), 17 VRM 1.0 joints, 0 open edges,
  0 bad edges, max valence 5, 1.32 s build + render.
- **Honest critique (what is ugly):**
  - From `PALMAR_BOT`, the thumb base looks slightly flat/stiff at the 1×2 palm hole rather
    than forming a plush thenar mound, and in `LEFT_FIST` the thumb curls underneath the palm
    instead of wrapping snugly across the index/middle fingers.
  - The elbow end is a blunt capped stump (no upper arm), so `LEFT_ARM_TWIST` rotates the
    whole forearm rigidly (`area 1.00`, not a true distributed forearm twist).
  - `topo_check` fails on `symmetry` (single left hand), `poles_ratio` (13.2 % vs 10 % whole-body
    cap, concentrated by 6 `reduce3` transitions + 3 webs + thumb hole + 5 fingertip caps), and
    `density` (5.17x jump into the thumb).

### Run 2 ([`scripts/trial_a_run2.py`](scripts/trial_a_run2.py))

![Trial A Run 2 — 4 views shaded and wireframe](trial_a_run2.png)

![Trial A Run 2 — bend sheet on PC](trial_a_run2_bend.png)

- **Numbers:** 496 verts, 494 quads (988 tris, 100 % quads), 17 VRM 1.0 joints, 0 open edges,
  0 bad edges, max valence 5, 1.21 s build + render.
- **What failed first and how it was fixed:** Round 1 failed `model bend` on `left_fist` at 95°
  with 1 squashed triangle (`fits_to_deg: 71.25°`). Because the MCP ring sat closer to the
  knuckle ring than the finger's inner radius on the little finger, 95° flexion pinched the
  inner crease. Pushing `j_mcp` from `0.22` to `0.27` of proximal length and widening
  PIP/DIP spacing + softening crease weights (`0.75/0.25`) cleared it to 0 bad triangles.
- **Honest critique (what is ugly):**
  - From `PALMAR_IN`, the thumb exit still shows a noticeable crease/step where `_tube` turns
    sharply out of the radial 1×2 hole, and the palm looks a bit paddle-flat across the
    metacarpals.
  - The intended gold sleeve cuff band (`0.60..0.68` of forearm height) fell completely between
    face centers on the coarse forearm rings and is invisible in the render.
  - Like Run 1, `LEFT_ARM_TWIST` has no parent upper arm so it reports `area 1.00`, and
    `topo_check` flags `symmetry`, `poles_ratio` (12.9 %), and `density` (3.84x).

## Trial B — Four-legged animal's front leg and shoulder

Script: [`scripts/trial_b_quadruped.py`](scripts/trial_b_quadruped.py), custom range of motion:
[`scripts/quadruped.rom.ron`](scripts/quadruped.rom.ron).

![Trial B — 4 views shaded and wireframe](trial_b_quadruped.png)

![Trial B — bend sheet on PC with quadruped.rom.ron](trial_b_quadruped_bend.png)

- **Numbers:** 350 verts, 348 quads (696 tris, 100 % quads), 6 joints (`chest`, `scapula_l`,
  `upper_arm_l`, `forearm_l`, `pastern_l`, `paw_l`), 0 open edges, 0 bad edges, 0 slivers,
  pole ratio 4.57 %, `ground` `min_z_cm = 0.0` (`on_zero_plane = true`, 8 sole verts), 1.15 s
  build + render.
- **Honest critique (what is ugly):**
  - From `FRONT_CHEST` and `BACK_RIB`, the shoulder sticks out like a small shelf because
    `shoulder ring 1` was pushed outward to keep the armpit clear during `scapula_l` and
    `upper_arm_l` rotation; a finished animal needs a fuller pectoral/ribcage contour over
    the glenohumeral joint.
  - The ribcage is a standalone capped sausage (no neck, no hind half, no right leg), and the
    paw is a simple mitten-like boot without separate toes.
  - `topo_check` with `plan={"uneven": True}` still reports a `4.59x` density jump between the
    coarse ribcage quads and the upper arm (no `density_borders` specified).

### What in the skill was written only for people

1. **All helper generators assume a human:** `body_tools.py`, `rig_tools.humanoid`,
   `humanoid_clips.py`, `hair_tools.py`, `cloth_tools.py`, `face_tools.py`, and `wrap_tools.py`
   only know human proportions, regions, and VRM 1.0 joints.
2. **`model bend` defaults to `humanoid.rom.ron`:** non-VRM joints are skipped with a warning
   until you author a `<creature>.rom.ron` and pass `--range <file.rom.ron>`. The skill did not
   mention `--range` or where the format lives (`crates/asset-pipeline/src/bend/humanoid.rom.ron`).
3. **Shoulder & rest pose (`shoulder.md`):** tells you to model the arm 45° down from a
   vertical torso. A four-legged animal's front leg hangs straight down at rest from a
   horizontal trunk; the top of the side hole maps to the **outer** side of the leg and the
   bottom maps to the **inner (chest)** side, and the ribcage ring around the hole needs a
   light scapula blend so scapula motion does not fold the hole's back edge.
4. **Elbow rest bend & forearm twist (`elbow-knee.md`):** assumes a nearly straight ~5° rest
   arm and 4 forearm rings for twist. A standing quadruped's elbow is already flexed ~35–40°
   (so a `+110°` ROM delta reaches `~150°` total and folds the crease; `+80°` from standing
   is ~118° total), its wrist (carpus) bends backward, and its forearm barely twists (2–3 rings
   for taper suffice).
5. **Flat-sole clamping (`foot.md`):** clamping every vertex under 1 cm to `z = 0` collapsed
   two consecutive paw rings onto one line and produced a `0.35°` sliver triangle. Only the
   bottom sole vertices should snap to `0`, keeping the side-wall vertices raised.

## Step 1 — Command audit of both skills

Every CLI command and Python snippet in `.agents/skills/character-art/` and
`.agents/skills/blender-asset/` was run against Blender 5.2.3 LTS and `cargo xtask`.

- **Commands that ran cleanly as written:**
  `cargo xtask art status|check|review|approve`, `cargo xtask model inspect` (`--fps`, `--once`,
  `--anim`, `--anim --json`, `--smooth`, `--topology`, `--strict`, `--profile bends`),
  `cargo xtask model bend`, `cargo xtask model intake --as prop|character`,
  `cargo xtask model shot`, `cargo xtask model pose`, `cargo xtask scene shot --platform pc`,
  `cargo xtask anim new`, `cargo xtask blender smoke`, `cargo xtask blender castle64`,
  `cargo xtask blender solid-eleven`, `blender -b --factory-startup -P tools/blender/topology_sheets.py -- "$PWD"`,
  `cargo test -p xtask --test blender_paint -- --ignored`,
  `cargo test --release -p xtask --test solid_eleven_poses -- --ignored --list`,
  `cargo xtask test` (runs `test_pc`), and `qa_render.py` / `color_tools.py` / `rig_tools.py` /
  `trino_export.py` / `ref_tools.py` / `measure_tools.py` / `hair_tools.py` snippets.
- **Commands/snippets that failed or differed (all fixed in the skills):**
  1. `character-art/SKILL.md` (`cloth_tools.py` snippet): `belt = ns["strap"](pts, ...)`
     referenced undefined `pts` (`NameError`). Fixed by building a 16-point waist ring `pts`
     from `t["landmarks"]["waist"][2]`.
  2. `character-art/SKILL.md` (`face_tools.py` snippet): called `face_bind(b, t)` on an
     unrigged body (`body(t, tier="full")`), which silently wrote **0** face weights because
     `face_bind` splits an existing `"head"` vertex group. Fixed by loading `rig_tools.py` +
     `cloth_tools.py`, calling `arm = ns["humanoid"](b, tier="full")` and `add_joints(arm, J)`
     before `face_bind(b, t)` (verified: 548 non-zero weighted entries).
  3. `character-art/SKILL.md` (Stage 8): `cargo xtask model inspect <model> --topology` defaults
     to profile `rigid` (or `prop`) on standalone `.glb` files not in the manifest. Updated to
     `--topology --strict --profile bends`.
  4. `character-art/SKILL.md` (Bends table): `humanoid_helpers` was ambiguous between the
     Blender rig argument (`humanoid(b, tier="full", helpers=True)`) and the manifest flag
     (`humanoid_helpers = true`), and `--range <creature.rom.ron>` was missing. Clarified both.
  5. `character-art/SKILL.md` (`ref_tools` / `measure_tools` / `topo_check`): did not mention
     loading `ref_tools.py`, that `measure_tools.py` uses **centimetres**, or that single-sided
     parts need `plan={"uneven": True}` in `topo_check`. Added concisely.
  6. `blender-asset/SKILL.md` (`paint_slots` & `solid_eleven_poses`): `paint_slots` rule
     callbacks take `_V` objects (`.x/.y/.z`, not subscriptable `c[2]`), and
     `solid_eleven_poses head_closeups` was missing the `cargo test --release -p xtask --test ... -- --ignored`
     wrapper. Fixed both.
