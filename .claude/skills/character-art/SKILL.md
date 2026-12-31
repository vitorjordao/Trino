---
name: character-art
description: Make a character, creature or any model with a face or a bending limb for Trino, in stages with gates — brief, model sheet, blockout, named parts with planned edge loops (eyes, mouth, ears, hands, shoulders, elbows, knees, hips, feet), join, rig, hair and clothes, color, tiers for PC/Web, 3DS and N64, checks in the game — from the base body of `tools/blender/body_tools.py`, with `cargo xtask art status|check|approve`, `topo_check`, `model inspect --topology` and `model shot`. Use for "make a character", "model a person/animal", "topology", "edge loops", "hands", "face", "the elbow collapses", "retopology", or before modeling anything that will be skinned.
---

# character-art: a character people accept, made in stages

A whole body asked for at once comes out bad, and fixing it costs more than making it
again. A character is a **plan of parts**: each part has loops that are named before they
are placed, a check that code runs, and a person who says yes. `blender-asset` owns the
export, the console budgets and the manifest; this skill owns the shape.

## Before the first vertex

1. `cargo xtask art status <name>` if `art/<name>/plan.ron` exists: it says what is
   approved, what waits for a person and what comes next. A new session starts there.
2. No plan: write one (format and a commented example: `art/README.md`).
3. Read the reference of **the part you are about to make**, only that one:
   `references/topology/<part>.md`.
4. `references/blender-api.md` before raw `bpy`: Blender 5 renamed many calls.

## Stages and gates

| Stage | What it decides | Gate |
|---|---|---|
| 0. Brief | Who it is, how near the camera gets, the targets, what it does | The plan: parts, triangles, borders |
| 1. Sheet | Front, side, back and three-quarter at one scale, neutral pose, landmarks | `ref_tools.sheet_check` (it names the view that disagrees), then **a person approves** |
| 2. Blockout | Proportion and silhouette with simple volumes | `ref_tools.compare(objs, sheet)`: the overlap, and what is off in centimetres |
| 3. Parts | One at a time: named loops first, surface after | `topo_check`, pictures, **a person approves each** |
| 4. Join | Borders with the same count; no loose piece | `topo_check` on the whole |
| 5. Rig | The standard skeleton (`rig_tools.humanoid`, ADR 0116), weights by rule, helpers | `weights_report`, then `cargo xtask model bend <models/x> --platform <p> --sheet out.png` |
| 6. Hair, clothes | Built around the body, never through it | `gap` (measure_tools); `model bend`'s crossings in every clip |
| 7. Color | UVs, paint, vertex colors | Pictures beside the sheet |
| 8. Tiers | PC and Web, 3DS, N64 from one source | `cargo xtask model inspect <model> --topology --strict --profile bends` |
| 9. In the game | The real light, distance and clips | `cargo xtask scene shot <scene> --platform <p>` |

**Stop at the two gates in bold.** Put the part in review
(`cargo xtask art review <name> <part> --note "..."`), show the pictures, ask. Never
approve for the person. A wrong proportion let through at stage 2 is paid for in every
stage after it. If nobody can answer, go on only with what doesn't depend on the answer,
and say what waits.

## Start from the base body (`tools/blender/body_tools.py`)

```python
ns = {}
exec(open(f"{repo}/tools/blender/body_tools.py", encoding="utf-8").read(), ns)
t = ns["proportions"]("adult", height=1.70, heads=6.5)   # BUILDS: adult, slim, heroic, child, chibi
o = ns["body"](t, tier="full")                            # "full" (PC/Web, 6 084 tris), "low" (3DS, 1 104 tris)
hand = ns["part"]("hand", t, tier="full", side="l")       # single part with open border: hand, arm, leg, foot, torso, head
parts = ns["body_parts"](t)                               # N64: 15 closed rigid pieces, 348 tris
rep = ns["quad_report"](o)                                # verts, quads, faces, tris, open_edges, bad_edges, valences, islands
```

- It is **a start, not a style**. Move its vertices, keep its loops. Two characters that
  look like the same doll are a failure: change the table (heights, widths, eye size),
  then the surface, then what they wear.
- Heights and widths come from the sheet: `proportions_from(landmarks, build="adult", **over)`.
  Load `ref_tools.py` and ask, don't judge by eye: `compare(objs, model_sheet("art/<name>/sheet.json"), exclude=["hair", "coat"])`
  answers `shoulders 3.1 cm too wide (front)`; `overlay` draws both outlines. Mark `loose: true`
  on what the drawing cheats on, or a correct model is "fixed" into a wrong one. `measure_tools.py`
  takes and returns **centimetres**, not metres.
- References: only our own drawings, or images whose license allows it, enter the repository.
  Others may be studied; never commit, trace or send them to a generator.
- Its faces are named (attribute `region`, names in `o["trino_regions"]`) and its joints are
  listed (`o["trino_joints"]`, from `body_joints(t)`): the checks and the rig read them.
  Give what you add a region too (`set_region`).
- Borders are a contract (`BORDERS`): `full` has `neck=24, shoulder=12, wrist=12, hip=16, ankle=16`;
  `low` has `neck=12, shoulder=6, wrist=6, hip=8, ankle=8`. `body_quads(t, tier="full", hands=True, head=True)`
  returns `(Quads, joints)` with `q.borders` populated.
- Not a person? Read `references/other-bodies.md`.

## Hair (`tools/blender/hair_tools.py`)

Load after `body_tools.py` into the same namespace (`ns`). Styles in `STYLES`: `"short"`, `"tied"`, `"long"`.

```python
import copy, os
repo, ns = os.getcwd(), {}
for f in ("body_tools.py", "hair_tools.py"):
    exec(open(f"{repo}/tools/blender/{f}", encoding="utf-8").read(), ns)
t = ns["proportions"]("adult")
b = ns["body"](t, tier="full")
style = copy.deepcopy(ns["STYLES"]["short"])
style["loose"] = [{"root": (8, 82), "through": [(0.056, 0.266, 0.470), (0.107, 0.379, 0.353), (0.150, 0.414, 0.204), (0.169, 0.411, 0.112)], "width": 0.17}]
h = ns["hair"](b, t, style, tier="full", seed=1, kind="locks")     # or kind="cards" (full only)
chk = ns["hair_check"](h, b, t, views=24, clear=0.0, stand_off=0.11)  # {ok, findings, numbers}; stand_off: no lock floats
J = ns["lock_joints"](h, links=2, parent="head")                   # spring chains for style["loose"]
ns["hair_weights"](h, J, parent="head")
```

Step-by-step helpers (`scalp`, `guides`, `locks`, `cards`):

```python
import os
repo, ns = os.getcwd(), {}
for f in ("body_tools.py", "hair_tools.py"):
    exec(open(f"{repo}/tools/blender/{f}", encoding="utf-8").read(), ns)
t = ns["proportions"]("adult")
head = ns["part"]("head", t, tier="full")
q_locks = ns["scalp"](head, t, line=24.0, lift=0.004)
curves = ns["guides"](head, t, ns["STYLES"]["short"], seed=1, steps=8)
ns["locks"](q_locks, curves, segs=5, thick=0.20, root=0.72, belly=0.35, name="hair")
locks_obj = q_locks.object("hair_locks")
q_cards = ns["scalp"](head, t, line=24.0, lift=0.004)
ns["cards"](q_cards, curves, segs=4, atlas=4, name="hair_card", layers=((1.0, 0.0), (0.72, 0.006)), seed=1)
cards_obj = q_cards.object("hair_cards")
```

- `scalp` lifts a cap over the skull with its rim turned inward; `guides` traces root-to-tip
  curves; `locks` builds closed 4-sided solids; `cards` builds layered UV strips with the lower
  layer darkened in vertex attribute `Shade`.
- Cutout cards use `alpha_cutoff: 0.5` (bare `0..=1`, ADR 0085 §6) in `assets/materials/*.material.ron`
  so cards write depth and cast cutout shadows on PC and Web without overdraw sorting; consoles
  ignore `alpha_cutoff` and use solid locks (`kind="locks"`). At 1080p on PC (4× MSAA, Vulkan
  timestamps, `docs/art/lamplighter/README.md`), cutout cards add ~0.32 ms GPU at 0.5 m and match
  solid locks within noise at 10 m.
- Measured triangles (adult, `seed=1`):

| Style | `full` locks | `full` cards | `low` locks (`low` body) | `parts` locks (`full` / `low` body) |
|---|---:|---:|---:|---:|
| `short` | 1 864 | 1 624 | 536 | 526 / 278 |
| `tied` | 1 674 | 1 464 | 492 | 512 / 264 |
| `long` | 1 826 | 1 592 | 536 | 526 / 278 |

## Clothes (`tools/blender/cloth_tools.py`)

Load after `body_tools.py` into the same namespace (`ns`).

```python
import math, os
repo, ns = os.getcwd(), {}
for f in ("body_tools.py", "rig_tools.py", "humanoid_clips.py", "cloth_tools.py"):
    exec(open(f"{repo}/tools/blender/{f}", encoding="utf-8").read(), ns)
t = ns["proportions"]("adult")
b = ns["body"](t, tier="full")
shirt = ns["garment"](b, ["chest", "waist", "shoulder", "upper_arm"], offset=0.006, thick=0.004, name="shirt")
coat = ns["coat"](b, t, length=0.55, rows=7, flare=0.10, folds=7, depth=0.016, open_front=2, collar=0.04)
skirt = ns["skirt"](b, t, length=0.45, rows=6, flare=0.10, folds=9, depth=0.014, top=("waist",))
tr = ns["trim"](coat, "front_l", width=0.012, thick=0.0025)
z_w = t["landmarks"]["waist"][2]
pts = [(math.sin(2 * math.pi * k / 16) * 0.2, -math.cos(2 * math.pi * k / 16) * 0.2, z_w) for k in range(16)]
belt = ns["strap"](pts, b, width=0.035, thick=0.006, lift=0.004, closed=True, taut=0)
btn = ns["button"]([0.0, -0.15, 1.2], [0.0, -1.0, 0.0], radius=0.009, thick=0.004, sides=6)
cl = ns["clearance"](coat, b, below=0.0)                           # {cm, at, inside}
```

Weighting, hiding, joining, and animated tail clearance (`tail_joints`, `add_joints`, `wear`,
`copy_weights`, `tail_weights`, `rigid`, `hide_under`, `joined`, `tail_follow`):

```python
import os
repo, ns = os.getcwd(), {}
for f in ("body_tools.py", "rig_tools.py", "humanoid_clips.py", "cloth_tools.py"):
    exec(open(f"{repo}/tools/blender/{f}", encoding="utf-8").read(), ns)
t = ns["proportions"]("adult")
b = ns["body"](t, tier="full")
shirt = ns["garment"](b, ["chest", "waist", "shoulder", "upper_arm"], offset=0.006, thick=0.004, name="shirt")
coat = ns["coat"](b, t, length=0.55, rows=7, flare=0.10, folds=7, depth=0.016, open_front=2, collar=0.04)
tr = ns["trim"](coat, "front_l", width=0.012, thick=0.0025)
btn = ns["button"]([0.0, -0.15, 1.2], [0.0, -1.0, 0.0], radius=0.009, thick=0.004, sides=6)
arm = ns["humanoid"](b, "full", helpers=True, name="rig")
J = ns["tail_joints"](coat, chains=6, links=3, parent="hips")
ns["add_joints"](arm, J)
ns["wear"](shirt, b)
ns["wear"](coat, b, J)                                             # or copy_weights + tail_weights:
ns["copy_weights"](tr, coat, only=None, limit=4)
ns["tail_weights"](coat, J, hold=0.22, parent="hips")
ns["rigid"](btn, "chest")
removed = ns["hide_under"](b, [shirt, coat], keep=1, reach=0.03)
dressed = ns["joined"]([b, shirt, coat, tr, btn], "dressed", limit=4)
acts = ns["build_clips"](arm, ("run",))
swing = ns["tail_follow"](arm, acts["run"], J, t, margin=0.022, hang=0.55)
```

- Weighting order: rig `b` with `humanoid(b, tier)` first, attach hanging chains via `add_joints`,
  copy/assign garment weights (`wear`, `copy_weights`, `tail_weights`, `rigid`), **then** call
  `hide_under` and merge with `joined`.
- Call `tail_follow` after `build_clips` so hanging coat/skirt chains swing clear of the thighs
  and shins (on `run`, the adult coat's tail stays ≥ +0.88 cm outside the posed legs on every 3rd
  frame and closes its loop).
- Note on `low` body: the coarse torso has no `"waist"` band (pelvis meets chest), so pass
  `top=("pelvis",)` to `skirt` on `low`.
- Measured triangles (adult):

| Piece | `full` (PC, Web) | `low` (3DS) |
|---|---:|---:|
| `garment` (shirt) | 780 | 256 |
| `coat` (7 rows, `open_front=2` / 3 rows, `open_front=1`) | 1 416 | 406 |
| `skirt` (6 rows / 3 rows, `top=("pelvis",)`) | 768 | 240 |
| `strap` (16 pts / 8 pts) | 128 | 64 |
| `button` (6 sides) | 16 | 16 |
| `trim` (`front_l`) | 380 | 196 |

## Faces (`tools/blender/face_tools.py`)

Load after `body_tools.py` into the same namespace (`ns`).

```python
ns = {}
for f in ("body_tools.py", "rig_tools.py", "cloth_tools.py", "face_tools.py"):
    exec(open(f"{repo}/tools/blender/{f}", encoding="utf-8").read(), ns)
t = ns["proportions"]("adult")
b = ns["body"](t, tier="full")
arm = ns["humanoid"](b, tier="full")                               # gives `b` the "head" group that `face_bind` splits
J = ns["face_joints"](t)                                           # 21 joints (jaw, lids, brows, cheeks, lips)
ns["add_joints"](arm, J)
ns["face_bind"](b, t)                                              # splits vertex group "head" (<= 4 weights)
P = ns["face_poses"](t)                                            # 13 poses: blink_l/r, brow_up/down, joy, anger, sorrow, surprise, a/i/u/e/o
posed = ns["face_pose"](b, t, {"joy": 1.0}, look=(0.0, 0.0))       # preview copy without armature
chk = ns["lid_check"](b, t, steps=5)                               # {ok, findings, numbers}
ns["face_file"]("assets/art/x.face.ron", "models/x", t, cells=None, life=True, distance=14.0)
```

- Helper meshes (PC/Web): `eyebrows(t, thick=1.0, arch=1.0)` (104 tris), `lashes(t, length=1.0)`
  (100 tris), `irises(t, size=0.56, pupil=0.45, light=True)` (68 tris).
- Consoles (3DS/N64): `face_plates(t, tier="low")` builds UV-mapped `face_eyes` and `face_mouth`
  patches (`low`: 24 + 12 = 36 tris; `parts`: 16 + 8 = 24 tris), and `face_cells(palette,
  size=(64, 32), mouth_size=(32, 16), over=8)` renders expression sprites (`eyes`: 8 cells,
  `mouth`: 10 cells).
- Weight query helpers: `face_weights(obj, t)`, `face_weights_at(P, region, t)`, and
  `face_matrices(t, weights, look=(0.0, 0.0), poses=None)`.

## Retopology by wrapping (`tools/blender/wrap_tools.py`)

For sculpted, scanned, or generated **people and humanoid parts** (head, hand, body), wrap
Trino's `body_tools` base topology onto the dense target instead of running an automatic
remesher. Wrapping keeps every planned loop (eye/mouth rings, 3 bend rings per joint,
`BORDERS` edge counts), exact X-mirror symmetry, face `region` labels, and warped
`trino_joints` so `rig_tools.humanoid` and `face_tools` work immediately. Trial numbers and
edge-loop pictures against QuadriFlow: `docs/art/retopology/README.md`.

Load after `body_tools.py` into the same namespace (`ns`):

```python
for f in ("body_tools.py", "wrap_tools.py", "topo_check.py", "trino_export.py"):
    exec(open(f"{repo}/tools/blender/{f}", encoding="utf-8").read(), ns)

t = ns["proportions"]("adult")
base = ns["part"]("head", t, tier="full")       # or part("hand", t, side="l"), or body(t, tier="full")
rep = ns["wrap"](base, target, (t["landmarks"], target_landmarks), out="retopo_head")
chk = ns["topo_check"](
    "retopo_head",
    profile="bends",
    plan={"joints": {}, "loose_pieces": ["eyeball_l", "eyeball_r"], "open_borders": {"neck": 24}},
)
# Standalone export gate (#392) before joining onto a body: cap the open neck border on a copy.
closed = ns["cap_part"]("retopo_head", drop=("eyeball_l", "eyeball_r"), out="retopo_head_closed")
ns["export_glb"]([closed.name], "target/retopo_head.glb", animations=False)
```

Then validate the exported `.glb` with the engine's topology gate:

```bash
cargo xtask model inspect target/retopo_head.glb --topology --strict --profile bends
```

- **How `wrap` works:** (1) smooth 3D thin-plate spline (RBF) warp through `landmarks`
  (auto-mirrored across X = 0 when `base` is symmetric, and updating `trino_joints`), (2)
  normal-checked nearest-surface projection so thin parts (ears, lips, eyelids, fingers) never
  snap across walls, and (3) surface-hugging tangential relaxation keeping loops even. Eyeballs
  and `mouth_bag` follow the warp smoothly without collapsing onto the outer shell.
- **Numbers returned:** `distance_mean_mm`, `distance_p95_mm`, `distance_worst_mm`,
  `folded_faces`, `worst_quad`, `symmetry_mm`, `open_edges`, `regions`, `seconds`.
- **When NOT to wrap:** non-humanoid creatures or arbitrary props (a dragon, quadruped, or
  rock) without a matching quad base; or a voxel blob whose fingers are fused together (separate
  the fingers first, or wrap `tier="low"` mitten hands).
## Bends: read the sheet, pick the fix (`cargo xtask model bend`)

Run it on every target before a person approves a character: each has its own weights (4 on
the PC and the Web, 2 on the 3DS, 1 on the N64). A tile shows a joint's worst pose from two
sides, bad triangles in red, and the measured width beside the **floor**, what linear blending
leaves of it (`cos(θ/2)`, squared for a twist).

| What it says | The fix |
|---|---|
| Wide enough, but the crease folds | More rings, nearer the inside of the bend |
| Thinner than the floor | Weights: a wider blend along the limb, equal across a seam |
| The floor itself is under the limit (elbow at 150°, forearm turned 85°) | A helper joint (`humanoid(b, tier="full", helpers=True)` + `humanoid_helpers = true` in the manifest): more rings can't pass the floor |
| The design or the tier can't meet it (a rigid N64 coat opens when it sits) | `bend.limits` with its `reason`; `airborne` for clips that leave the ground |

A limit set to what was measured keeps a model from getting worse. It does not say it is good:
look at the sheet. For non-humanoids, pass `--range <creature.rom.ron>` (format in
`crates/asset-pipeline/src/bend/humanoid.rom.ron`), because the default humanoid range skips
non-VRM joints.

## Color (`tools/blender/paint_tools.py`)

`unwrap` (seams on the plan's borders and the inside of limbs) → `project` from the sheet's
views → `flatten` onto the palette (a drawing's own shadows go) → `fill_unseen` or `paint` by
rule → `to_vertex` for the N64 and the 3DS. What no view sees stays transparent and is
reported: never let it be invented. Hands and face need more texels: say it in the density.

## A generated or downloaded model

`cargo xtask model intake <file.glb> --as prop|character` before any time in Blender.
**Worth it:** rigid props, far scenery (`far`), a shape to build over (`shape`), and what
`mesh_tools.clean` repairs (`clean`). **Not worth it:** a face, a hand, clothes or anything
that bends: no loops where it bends, faces inside, uneven density. Write `[models.x.origin]`
(author, source, license; tool and prompt when generated) the day it comes in; this repository
takes only its own or CC0 art.

## How to work

- **One part a round, one element a step.** A round makes one region; a step adds one
  ring, strip or bridge. Agents that plan the loops first keep about 43 % of a surface on
  closed loops; without that step, 9 % (QuadLoom, table 4).
- **Pictures to judge, tools to place, code to check.** Never read a coordinate off a
  picture: ask `measure_tools` (`section`, `distance`, `gap`, `symmetry`, `ground`).
  Never call a part good from its numbers alone: draw it.
- **Look every time you change the shape**, from at least three views, once with the wire
  and once without. Most defects (a hole behind a fold, a flipped ring) show from one side.
- **A reviewer who did not build it.** Give a fresh subagent the sheet, the pictures and
  the numbers, not your explanation. Ask what is wrong, not whether it is good.
- **Fix the traceback first.** Most first failures are calls Blender renamed. Read the
  whole error; prefer a helper of `tools/blender/` to raw `bpy`.
- **Keep the script, not the .blend.** The model is what the script makes: same input,
  same bytes. A hand edit nobody can repeat is lost at the next change.
- **When a part is wrong twice, go back one stage.** Bad surface on wrong loops, or good
  loops on wrong proportions, can't be polished.

## Loops: what every part shares

- **Three closed rings at a joint that bends** (two on the 3DS, none on the N64): one on
  it, one each side, closer together on the side that folds. With one ring the limb folds
  like paper; more than five only cost vertices.
- **Quads where it bends.** Triangles are fine where nothing moves and nobody looks.
- **Poles** (vertices without 4 edges) go where the surface neither bends nor shines: the
  cheek, the outside of the shoulder, the palm, the crown. Never on an eyelid, a lip or a
  ring of a joint. 5 edges is a tool; 6 is a mistake.
- **From many columns to few:** `Quads.reduce3` (three edges onto one, 4 quads). Two never
  share a vertex, or it gets 6 edges.
- **Even density.** A face twice as fine as its neighbor shows as a dent in the light.

| Part | Reference | Picture |
|---|---|---|
| Eye | `references/topology/eye.md` | `docs/art/topology/eye.png` |
| Mouth | `references/topology/mouth.md` | `docs/art/topology/mouth.png` |
| Ear | `references/topology/ear.md` | `docs/art/topology/ear.png` |
| Hand | `references/topology/hand.md` | `docs/art/topology/hand.png` |
| Shoulder and armpit | `references/topology/shoulder.md` | `docs/art/topology/shoulder.png` |
| Elbow and knee | `references/topology/elbow-knee.md` | `docs/art/topology/elbow.png`, `knee.png` |
| Hip | `references/topology/hip.md` | `docs/art/topology/hip.png` |
| Foot | `references/topology/foot.md` | `docs/art/topology/foot.png` |

The pictures are drawn from `body_tools`: after changing it, redraw them with
`blender -b --factory-startup -P tools/blender/topology_sheets.py -- "$PWD"`.

## Tiers: the same character three times

| | PC, Web | 3DS | N64 |
|---|---|---|---|
| Base body | `full`, 6 084 triangles | `low`, 1 104 | `parts`, 348 (15 pieces) |
| Joints, weights | up to 128, 4 | up to 32, 2 | rigid, 1 |
| Rings at a bend | 3 | 2 | the end hides in the neighbor |
| Fingers, face | modeled (21 face joints) | mitten, `face_plates` (36 tris) | box, `face_plates` (24 tris) or quads |

Each tier is the same description with other counts, **never a decimated copy**:
decimation cuts exactly the loops that hold the bends.

## What failed before (keep adding)

- A hand judged closed and from the side passed with fingers a third too long. Judge it open,
  seen square to its back: the eye measures a finger from the knuckle, where the groove starts,
  not from the web. The palm (wrist to web) is longer than the middle finger.
- A feature narrower than the grid's columns (the nose) takes the columns' width whatever its
  function says: move the columns onto it (`nose_x`), then measure the mesh, not the function.
- A loose lock drawn free of the head reads as a broken piece. Keep it on the hair and let the
  springs lift it; `hair_check(..., stand_off=0.11)` hears one that floats.
- A limb whose section turns past 45° in one step: the vertex order must turn with it, or
  the ring crosses itself. In `_tube` the sixth value of a station is the direction that
  stays "back"; carry it around the turn (the heel did this wrong at first).
- A dome closed by a grid needs an odd number of columns when an edge faces the front,
  or it leans to one side.
- A torso's hole narrower than the arm makes pointed shoulders: raise and widen the torso
  before touching the arm.
- "Recalculate outside" on an open shell (coat, sleeve, iris) turns it inside out: orient it
  with `Quads.turn_like` against faces you know.
- Drawing the character's own eyes larger than the body's without moving the head's rows
  folds the skin around them: set `t["eye_radius"]` in the table, not on the mesh.
- The N64's upper arm must start inside the trunk, or the shoulder opens when it lowers.
- Known in the base body and not fixed: two 6-edge vertices at the root of each thumb, 5-edge
  poles inside the reach of the hip (`KNOWN` in `tools/blender/smoke_body.py`; anything new
  fails `cargo xtask blender smoke`).
- Judge in the engine, not only in Blender: `scene shot` showed a fringe over the brows and
  a face without features that Blender's light had made look finished.
- `topo_check` defaults to X=0 mirror symmetry and a 10 % whole-body pole cap: pass
  `plan={"uneven": True}` on a single-sided part (a left hand, one leg), and expect a
  standalone 5-finger hand to sit near ~13 % poles until joined to a body.
- Standalone `.glb` files checked with `model inspect --topology` default to profile `rigid`
  (or `prop`): pass `--strict --profile bends` for a skinned part.
- Keep the rings before and after a hinge at least the limb's inner radius from the joint
  center: closer rings fold inner-crease triangles across the joint plane at 90°+ even with
  three rings (seen on finger MCPs and a quadruped elbow).
- Snap only the bottom sole vertices to `z = 0` and keep the side-wall vertices raised:
  clamping whole paw/foot rings under 1 cm collapses consecutive rings onto one line and
  creates sliver triangles.
