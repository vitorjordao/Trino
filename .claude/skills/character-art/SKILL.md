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
| 5. Rig | The standard skeleton (`rig_tools.humanoid`, ADR 0116), weights by rule, helpers | `weights_report`; the bends, looked at in pictures |
| 6. Hair, clothes | Built around the body, never through it | `gap` (measure_tools) in every clip |
| 7. Color | UVs, paint, vertex colors | Pictures beside the sheet |
| 8. Tiers | PC and Web, 3DS, N64 from one source | `cargo xtask model inspect <model> --topology` |
| 9. In the game | The real light, distance and clips | `cargo xtask scene shot <scene> --platform <p>` |

**Stop at the two gates in bold.** Put the part in review
(`cargo xtask art review <name> <part> --note "..."`), show the pictures, ask. Never
approve for the person. A wrong proportion let through at stage 2 is paid for in every
stage after it. If nobody can answer, go on only with what doesn't depend on the answer,
and say what waits.

## Start from the base body

```python
ns = {}
exec(open(f"{repo}/tools/blender/body_tools.py", encoding="utf-8").read(), ns)
t = ns["proportions"]("adult", height=1.70, heads=6.5)   # adult, slim, heroic, child, chibi
o = ns["body"](t, tier="full")                            # "low" for the 3DS
parts = ns["body_parts"](t)                               # the N64's rigid pieces
```

- It is **a start, not a style**. Move its vertices, keep its loops. Two characters that
  look like the same doll are a failure: change the table (heights, widths, eye size),
  then the surface, then what they wear.
- Heights and widths come from the sheet: `proportions_from(landmarks)`. Then ask, don't judge by
  eye: `compare(objs, model_sheet("art/<name>/sheet.json"), exclude=["hair", "coat"])` answers
  `shoulders 3.1 cm too wide (front)`; `overlay` draws both outlines. Mark `loose: true` on what
  the drawing cheats on, or a correct model is "fixed" into a wrong one.
- References: only our own drawings, or images whose license allows it, enter the repository.
  Others may be studied; never commit, trace or send them to a generator.
- Its faces are named (attribute `region`) and its joints are listed (`trino_joints`):
  the checks and the rig read them. Give what you add a region too (`set_region`).
- Borders are a contract (`BORDERS`): a hand made elsewhere fits when its wrist has 12.
- Not a person? Read `references/other-bodies.md`.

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
| Base body | `full`, 6 000 triangles | `low`, 1 100 | `parts`, about 350 |
| Joints, weights | up to 128, 4 | up to 32, 2 | rigid, 1 |
| Rings at a bend | 3 | 2 | the end hides in the neighbor |
| Fingers, face | modeled | mitten, painted | a box, painted |

Each tier is the same description with other counts, **never a decimated copy**:
decimation cuts exactly the loops that hold the bends.

## What failed before (keep adding)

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
