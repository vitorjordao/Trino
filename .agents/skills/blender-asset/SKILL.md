---
name: blender-asset
description: Build a low-poly 3D asset in Blender for Trino — static props or animated objects/characters — from blockout to a validated .glb in the manifest. Covers Trino's real limits (vertex colors, rigid or smooth skeleton, 32 joints on the consoles and 128 on the PC and the Web, N64 budgets), vertex-color painting, rigid-part animation, QA renders, glTF export and the `cargo xtask model inspect` acceptance gate. Use when modeling, coloring, rigging, animating or exporting any model for a Trino game, or when replacing a fake object with real art. Buildings (foundations, worn walls, roof edges, chamfers, corner unwraps, vertex masks, map baking) are in references/buildings.md.
---

# blender-asset: Blender → Trino

Making a person, a creature or anything with a face or a bending limb? Start at the
`character-art` skill (stages, base body, loops, checks); come back here for the export,
the budgets and the manifest.

Every rule here comes from the engine's actual bake (`crates/asset-pipeline/src/model.rs`)
or from production lessons. **Follow the stages in order and do not skip the gates.**
If you learn something new, update this skill and `tools/blender/` in the same session.

## What Trino can and cannot draw (read first)

| Topic | Trino reality | Consequence in Blender |
|---|---|---|
| Color | **Vertex colors** by default. Bake priority per vertex: `COLOR_0` → base-color **texture sampled at the vertex UV** (nearest) → base-color **factor**, always × factor. **Textured models** (manifest `texture = "sprites/x"`): UVs (`TEXCOORD_0`) are kept and one small texture is sampled at runtime, modulated by the vertex color | Default: detail = geometry or per-face color; a palette atlas (flat color cells) works. Textured: one power-of-two texture per model, ≤ 4 KB on N64 (32x32 RGBA16, 64x64 CI4) — tiling surfaces (walls, floors, crates), not painted 512 px skins. **That is the consoles' rule.** On the PC and the Web a texture may be 512 or 1024 with its mipmaps, a painted character skin included, and a surface may add a normal map, an occlusion / roughness / metalness map and a height (`add-asset` › Data maps): put the grain, the joints and the ornaments there and not in triangles. |
| Lighting | Engine-side: `Gouraud`, `Flat` or `Unlit` materials (`assets/materials/*.material.ron`), per vertex on the consoles; on the PC and the Web highlights, lamps and the maps of a surface are per pixel | Model for the faceted look; the material (not Blender) decides shading. |
| Animation | **Rigid skeleton**: each vertex follows exactly one joint. Skins: heaviest weight wins. No skin + animations: **every scene node is a joint** | Rigid parts (one object per moving part) or an armature with weight 1.0 per vertex. Blended weights crack at joints — or opt into `skinning = "smooth"` in the manifest (two joints per vertex, ~3% more CPU per draw; `model inspect --smooth` reports blended vertices) for meshes that must bend (tails, cloth strips). |
| Limits | ≤ **32 joints** (the PC and the Web take **128** with `skinning = "smooth4"`: four weights per vertex, issue #178; the N64 and the 3DS refuse a rig over 32 at the bake, so give them a reduced model as a variant), **one skin**, ≤ **65 535 vertices**, triangles only, no morph targets, CUBICSPLINE tangents dropped | Merge static parts into their parent; LINEAR keys. |
| Budget | The **N64 cost estimate** `model inspect` prints (CPU T&L ≈ 7 µs/vertex + 17 µs/triangle + 0.18 ms/draw, + ~37 µs per visible triangle) — `model inspect` no longer prints a triangle-cap percentage | A 30 fps frame affords roughly 550–650 triangles of CPU T&L today, fewer with many draws: props tens of tris, characters well under 100 (castle64's boar: 70 tris ≈ 2.5 ms; the player is 5 draws, 138 tris ≈ 5 ms of T&L). Heavier art needs levels of detail: the bake makes them (`lods`, below). |
| Format | glTF 2.0 (`.glb`), Y-up, right-handed, meters | Export with the exporter's Y-up option; 1 Blender unit = 1 m. |
| World & facing | Trino's world is **Y-up, left-handed** (+X right, +Y up, +Z forward); **Blender −Y = glTF +Z = Trino +Z** (verified by `cargo xtask blender smoke`). Without `mirror_x`, glTF's right-handed coordinates copy as-is and draw mirrored left-to-right | Model the front looking at Blender's −Y (Front view, numpad 1). Set `mirror_x = true` in `[models.<name>]` so the bake negates X (`S = diag(-1, 1, 1)` — positions, normals, winding, skeleton, inverse binds, clips, bounds, collision) and the model draws exactly as Blender shows it. |
| Clip timing | Each clip starts at its **first keyframe** (Blender exports from frame 1 = 1/24 s; the bake removes the offset) | Key from frame 1 (or 0); close loops by repeating the first key `length` frames later. |
| Clips | Sampled at manifest `anim_fps` (default 15); loop unless listed in `once` | Close loops (last key = first). Name actions/NLA tracks exactly like the clips the game uses. |

castle64's characters and doors are built by a Blender script,
`tools/blender/castle64_models.py` (`cargo xtask blender castle64`), with only the faces
a camera can see. It is the reference for **budgeted static props and rigid parts**:
- the hand-rebuilt KayKit doorway: 1068 → 75 triangles;
- the boar, the stage doors and the player parts.

Reference models built exactly this way (generated in `xtask/src/showcase_assets.rs`):
`assets/shared/models/showcase/robot.glb` (body → head/arms/legs, clips `idle`, `walk`,
`wave`) and `windmill.glb` (tower + rotor, clip `spin`). Inspect them first:
`cargo xtask model inspect assets/shared/models/showcase/robot.glb --fps 20 --once wave`.

## Tools (`tools/blender/`)

Load once per Blender session (functions persist in `driver_namespace` between MCP calls):

```python
import bpy, os
ns = bpy.app.driver_namespace
ns["SCRATCH"] = r"<a scratch folder>"       # QA renders go here
ns["REPO"] = r"<path to the Trino repo>"
for f in ("qa_render.py", "color_tools.py", "rig_tools.py", "trino_export.py"):
    exec(open(os.path.join(ns["REPO"], "tools", "blender", f), encoding="utf-8").read(), ns)
result = {"ok": True}   # some Blender MCP servers require `result` to be a dict
```

| Script | For |
|---|---|
| `qa_render.py` | `shot`, `sheet`, `turntable`, `clip_sheet`, `orient_mode` (renderable face orientation), `vertex_color_mode` |
| `color_tools.py` | `Painter` (per-face colors by 3D rules: `fill`, `paint`, `gradient`, `noise`, `ambient_occlusion_floor`, `commit`), `paint_slots` (`_SLOT` color slots), `palette_from_materials`, `report` |
| `paint_tools.py` | Character textures (#401): `unwrap`, `atlas`, `project`, `flatten`, `fill_unseen`, `paint` (lines, patches, gradients, soft shade, `_SLOT`), `to_vertex`, `canvas` |
| `rig_tools.py` | `part_report` (joints vs 32), `set_pivot`, `key_rot`, `key_loc`, `make_clip`, `rigid_check`, `snap_rigid`, `bake_to_deform`; the standard humanoid (#395, the `animation` skill): `humanoid`, `weights_by_rule`, `weights_report`, `parts_rig` |
| `humanoid_clips.py` | `build_clips` (walk, run, idle, wave on any proportions), `transfer_action` (to a smaller tier), `stash_armature_clips` |
| `ground_tools.py` | The ground under buildings and roads (#375): `conform`, `road`, `scene_path`, `restore` (see "Ground under buildings and roads") |
| `trino_export.py` | `stash_clips` (one NLA track per clip), `export_glb` (version-tolerant options; every color attribute unless `all_colors=False`), `inspect` (runs the engine's bake) |
| `arch_tools.py` | Buildings (#371): `foundation`, `loops`, `age`, `soft_edges`, `roof_edges`, `stitch_corner`, `density`, `masks`, `bake_maps`, `elevations`, `variant`; `qa_render.part_sheet`. See `references/buildings.md` |

> **Status:** validated end to end on **Blender 4.5.14 LTS and 5.2.2 LTS** (headless) by
> `cargo xtask blender smoke` (`tools/blender/smoke_test.py`): a static prop and a
> rigid-part character built from scratch with these tools, exported, and gated by the
> engine's bake (triangles, size, joints, clips, loop flags, facing), plus QA renders
> (turntable, orient mode, clip sheet) in `target/blender_smoke/`. The command skips
> cleanly where Blender is not installed (`$TRINO_BLENDER`, PATH, `~/.local/opt/blender*`).
> Exporter option names drift between versions — `export_glb` drops unknown options and
> reports them in `skipped_options` (4.5: only the legacy `export_colors`).
> **`inspect` and the editor's Scene view are the gates that count.**

Fixed while validating (keep in mind on other versions): after `stash_clips` and after
`export_glb` the parts are put back in their **rest pose** (`restore_rest`) — before, the
viewport and QA renders kept the last sampled pose; `clip_sheet` plays the clip on **every**
part that has a `<clip>__<object>` action, not only the object passed.

Working with an AI agent: any Blender MCP server that can run Python works
(`execute_blender_code`-style tools). Without MCP, run the same snippets in Blender's
Python console or `blender --background file.blend --python script.py`.

## Stage 0 — Inspect and plan

1. List objects, vertex/face counts, modifiers, materials, color attributes, armatures,
   actions. `ns["report"]("Obj")`, `ns["part_report"]("Root")`.
2. `turntable` + close-ups. Note **where the object faces**: models face **+Z in Trino**
   = **−Y in Blender** (verified: `cargo xtask blender smoke`, gate
   `facing_minus_y_is_plus_z`) — and its right side.
3. If it replaces a **fake object** (`assets/shared/models/proxies/*.prim.ron`), read the
   proxy's dimensions: the real model should occupy the same box so gameplay keeps working.
4. Decide: **static**, **animated prop** (rigid parts), or **character** (rigid parts or
   armature). Write the clip list with names and durations.

## Stage 1 — Mesh

- Apply Mirror (or let the exporter apply modifiers), merge by distance (1e-4), recalc
  normals outside. Gate: 0 non-manifold edges on closed parts, no stray vertices.
- Low-poly faceted style: details that are just color go to the color stage, not geometry —
  **anything that must read in-game needs geometry, face color or (textured models) the
  one small tiling texture**.
- Moving parts as **separate objects** with the origin at the pivot (`set_pivot`): shoulder,
  hip, hinge, axle. Static decorations: join them into their parent (Ctrl+J) to save joints.
- Scale: real meters (`proxies/hero-capsule` is 1.7 m). Root origin at the base (y = 0).
- Budget gate: `report` triangles; keep repeated props small.

### Texel density before unwrapping (issue #363, ADR 0120)

Read the project's `[art] texel_density` first: it fixes the size of the UVs. A face
`L` metres long that should get `d` px/m with an `S`-pixel texture covers `L * d / S`
repeats (a 2 m wall at 256 px/m with a 512² texture: UVs 0..1; with a 256² tile: 0..2).

- **Tile instead of enlarging.** Walls, floors and roofs repeat a small tile; only what
  a player looks at closely gets unique UVs.
- Keep U and V even (`cargo xtask model inspect models/x` prints the stretch; 1 is
  none) and the densities of neighboring parts alike (median, 5th, 95th percentile).
- The texture table and its costs are in `add-asset`. Run `model inspect` after
  exporting, before dressing the scene: it is the gate between modeling and dressing.

### Pay only for faces a camera can see (N64)

The CPU T&L transforms and tests every triangle you ship, including:
- back faces, which are culled only after the transform;
- faces buried inside another part, which only the z-buffer hides.

Each one costs ~17 µs per vertex plus ~26 µs per triangle. Back faces have been
rejected before clipping since 2026-10-13, but they still pay for their vertices and
the test.

What worked on castle64 (`tools/blender/castle64_models.py`):
- **Drop buried faces:** a box face lying entirely inside another box goes. Parts may
  still interpenetrate, because every target z-buffers.
- **Drop faces no camera reaches:**
  - soles and bases on the ground;
  - the back of a prop set against a wall;
  - a creature's underside when the camera always looks down on it.

  Check with `orient_mode`. Red is fine only where no camera goes.
- **Rebuild heavy kit pieces by hand** at the same extents, origin and palette. The
  KayKit doorway (`door_kaykit.glb`) was 1068 triangles and cost ~64 ms per frame for
  ~20 px of screen. `door_castle.glb` is 75 triangles and looks the same in game (0.16%
  of pixels changed across nine views).
- **Results:**

  | Model | Before (tris) | After (tris) |
  |---|---|---|
  | boar | 120 | 70 |
  | stage door | 60 | 44 |
  | torso | 60 | 50 |
  | arm | 24 | 22 |
  | leg | 24 | 22 |

  The old boar's mane box was buried inside its body: 12 triangles nobody ever saw.

Traps, measured:
- **A boolean union of the parts makes it worse.** It cuts every face another part
  passes through, and the triangulation pays for the holes: the boar went 120 → 184
  triangles.
- **Blender's n-gon fill can mangle a concave outline.** A wall face with an arch
  notch came out with back-facing triangles across the opening. Build concave faces
  from convex pieces (fans from a corner), and check `orient_mode` from the front.
- **Count vertices in the GLB (`model inspect`), not the transforms.** The glTF exporter
  shares a flat quad's 4 vertices fine (boar: 140 vertices for 70 triangles).
  `perf_budget`'s `verts` counts vertex-cache misses. Those were 210 (3 per triangle)
  until the bake started reordering for the cache, and the same file then dropped
  to 140.

## Stage 2 — Color

- Paint by **3D rules** with `Painter` (position, angle around the body axis, height
  gradients), never by UV. Region borders are smooth curves; continuous features (belts,
  stripes, mouths) go all the way around — check front, side **and from below**.
- Multi-material kits (Kenney/Quaternius/KayKit): `palette_from_materials` bakes material
  colors into the color attribute; or keep a palette texture and rely on the vertex-UV
  sampling rule (each face's UVs inside one flat cell).
- Gate: `vertex_color_mode(True)` + `turntable` — this is what Trino shows before lighting.
- **COLOR_0 is linear** (glTF spec). Blender exports the color attribute linear.
  Since 2026-10-13 the bake converts it back to display sRGB bytes
  (`color0_to_display`; Trino vertex colors are display bytes, like texels). Before
  that, every Blender-painted model came out much darker in game: (200, 120, 80) →
  (147, 48, 20). `Painter` already stores linear values, and Trino's own generators
  now write linear `f32` colors too.
- Don't export materials over vertex colors. The bake multiplies COLOR_0 by the
  material's base-color factor, so the color would apply twice. After
  `palette_from_materials`, clear the material slots, or write the colors directly as
  `castle64_models.py` does.

### Color slots: one model, many color schemes

A character drawn many times in different colors (skin, hair, top, bottom) is ONE
model. Mark the recolorable regions with color slots, and the game passes the colors
per draw (`ModelParams::palette`).
- **Slots:** 0 keeps the baked color; 1..4 multiply it by palette entry slot-1, rounded
  `(a·b + 127) / 255`, before tint and lighting. The palette's alpha is ignored.
- **Paint slot regions white in COLOR_0**, with their AO or shading painted in. White
  times the entry gives exactly the palette color, and darker paint gives it shaded.
  Anything that must not change (eyes, shoes, a logo) stays in slot 0 with its real
  color.
- **Mark them** with `ns["paint_slots"](name, [(rule, slot), ...])`. It writes the INT
  FACE attribute `_SLOT` by the same 3D rules as `Painter` (`rule(c, n)` receives `_V`
  vectors with `.x/.y/.z`, not subscriptable `c[2]`), and later rules win.
- **Keep the FACE domain.** The exporter then splits vertices on slot borders. A shared
  POINT-domain vertex has one slot for all its faces, so Gouraud blends the palette
  color into the neighbor region.
- **Export** with `export_glb`, which sets `export_attributes=True`. Without that option
  Blender drops every custom attribute.
- **Verified on Blender 5.2.2** (`cargo xtask blender smoke`, gate `color_slots_export`):
  INT, INT8 and FLOAT on POINT, INT on FACE and FLOAT on CORNER all exported as a
  float SCALAR `_SLOT`. The bake rounds floats and rejects values outside 0..4 with
  the file name.
- **Gate:** `model inspect` prints `color slots: N vertices keep their color; slots 1-4
  have a / b / c / d`. In the JSON it is `slot_vertices` (`null` without slots).
- **Cost:** on the N64 a palette draw stays on the RSP (the colored overlay multiplies
  each vertex by its slot's entry, GitHub #122) but is never memoized, so each one pays
  the full draw setup (~0.1 ms of CPU, `micro-palette`). Draw a crowd's recolored characters one after
  another (an overlay switch per change of overlay) and budget it with `model inspect`.

### Surface palettes: many surfaces, one material (issue #367)

A model with `palette = "surfaces/<name>"` in the manifest picks a surface per vertex
(add-asset skill › Surface palettes). Paint it as float attributes on the mesh's points,
`_ENTRY` (the entry's `index`), `_DIRT`, `_OCCL` (1 = lit) and `_WET`, and export with
`export_attributes=True` (`export_glb` does). A model that already follows the Witcher 3
layout keeps its second color set and says `surf = "color1"`: red occlusion, green the
entry in steps of 16, blue dirt. Paint it as a float color, or use `_ENTRY`: a byte color
is exported through sRGB to linear, so a painted 128 arrives as 55 and names another
surface. An entry changes where a vertex changes, so split the
mesh's edges where two surfaces must meet hard. Check with `model inspect models/<name>`.

### Character textures (`paint_tools.py`, issue #401)

For PC and Web characters that carry a painted texture (while the N64 and 3DS tiers bake
down to vertex colors from the same source), load `tools/blender/paint_tools.py` into the
shared namespace. All operations are vectorized in NumPy and deterministic (two runs write
identical UVs and PNG bytes).

| Helper | Does |
|---|---|
| `unwrap(obj, seams="regions", density=None, mirror=False, per_region=None, size=1024, margin=4)` | Cuts seams on region borders (`"regions"`, `"parts"` via `PAINT_PARTS`, or `{group: [regions]}`) and along the inside of limbs, lays tubes out as straight quad strips, mirrors halves when asked, applies per-region density multipliers (e.g. `{"face": 2.0}`), and skyline-packs with texel margins. Returns planned vs actual px/m, worst/mean stretch per region, overlap texels and waste %. |
| `atlas(objs, size=1024, **kw)` | Packs multiple objects (body, hair, coat, accessories) into one shared texture (`unwrap` across the list). |
| `project(obj, sheet, views=None, size=1024, occlusion=True)` | Projects orthographic sheet cameras (`sheet.json` path/dict or `ref_tools.model_sheet` dict) onto the UVs: front view prioritized, weighted by facing angle, BVH ray-cast occlusion, feathered borders. Unseen texels stay marked (`alpha = 0`, `tex.unseen_mask`) and their area share is reported — never invented. |
| `flatten(tex, palette, soft=0.0)` | Removes the drawing's baked light and shade by snapping each written texel to the nearest shaded reading of `palette` in OKLab (`soft > 0` pulls texels within that OKLab distance instead of a hard snap). |
| `fill_unseen(tex, obj=None, how="region", colors=None)` | Explicit separate step to color texels no camera saw, from `colors` ({pattern: rgb}) or the region's seen median (`how="region"`), or nearest seen surface texel (`how="nearest"`). Regions with neither stay unseen and reported. |
| `paint(tex, obj, ops)` | Procedural surface ops placed in meters by region and edge loop (`fill`, `line`, `patch`, `gradient`, soft border/under-chin `shade`, and `slot` to write `_SLOT` on all faces of a region — mirrored halves included — and convert its texture to grayscale luminance). Same ops repaint cleanly after mesh edits. |
| `to_vertex(obj, tex)` | Averages the texture into linear `COLOR_0` (`Col`, CORNER domain) on the same mesh or a console mesh (N64 `body_parts` / 3DS `low` tier) by nearest-point surface transfer; preserves sharp region borders, transfers `_SLOT` if present, and lists triangles whose detail is lost (> `lost`/255 over > `share` of area). |
| `canvas(obj, size=1024, color=None, image=None)` | Creates a blank, flat-colored, or PNG-loaded `PaintTex` over an unwrapped mesh. |

**Order of steps:**
1. `unwrap` (or `atlas` for multi-part characters) → verify `overlap_texels == 0`, face stretch within limit (`<= 1.5`), and region density within 20% of the plan.
2. `project` from `art/<char>/sheet.json` → inspect `unseen_pct` and `unseen_by_region`.
3. `flatten` with the character's sRGB palette to remove the drawing's own shading.
4. `fill_unseen` explicitly with region palette colors (or `how="nearest"` for narrow hidden strips) until `unseen_pct == 0`.
5. `paint` crisp lines, gradients, under-chin/hem `shade`, and any `slot` regions (`_SLOT` 1..4).
6. `tex.save("assets/shared/sprites/<char>.png")` and `export_glb` (clear materials so the bake does not multiply colors twice).
7. `to_vertex(console_mesh, tex)` for the N64 / 3DS tiers; inspect `lost` triangles to decide which details need extra geometry on consoles.

**Color space (verified end to end by `cargo test -p xtask --test blender_paint -- --ignored`):**
- Every input RGB, palette entry, sheet image and saved PNG (`tex.save(...)`) is **sRGB 0..255**.
- `to_vertex` converts averaged sRGB samples to **linear** before writing `Col` (`BYTE_COLOR` on `CORNER`), matching `Painter` and the glTF `COLOR_0` spec; the engine's bake converts `COLOR_0` back to display sRGB bytes so PC textured draws and console vertex-colored draws match the sheet.

### Trim sheets: map by strip name (`trim_tools.py`, issue #369)

A part that repeats a profile (cornice, jamb, plank, beam) takes a strip of a trim
layout instead of a texture of its own (`add-asset` › Trim sheets).

```python
ns = {"__name__": "trino_trim", "REPO": repo}
for f in ("trino_export.py", "trim_tools.py"):
    exec(open(os.path.join(repo, "tools", "blender", f)).read(), ns)
ns["REPO"] = repo
layout = ns["load_layout"]("doorway")        # the file the engine checks against
ns["map_faces"](obj, [0, 1, 2], "cornice", along="x", layout=layout)
ns["trim_report"](obj, layout)               # faces by strip; across, padding, none
```

- `along` is the world axis that runs along the strip. A row of quads that runs
  that way is straightened (a curved cornice, an arch, a door surround). A row
  across it (two courses stacked up a wall, a pillar's sides with `along="z"`)
  is unfolded flat, or face by face when it bends and is too tall for the strip.
- A face taller than its strip shrinks, keeping its shape (`fit="auto"`), and
  one more than 4/3 taller is then off the layout's density: pick a taller strip
  or cut the face. A `Bevel` strip takes a chamfer of any width.
- A curve that is straightened stretches its faces when its steps are coarse for
  its radius: a band 0.44 m wide around 0.6 m cut every 15° is past the 1.25
  limit. Cut it finer or make the band narrower.
- `map_faces` returns both as `warnings` (and prints them), the ones `model
  inspect` will give. `trim_report` counts polygons, `model inspect` triangles.
- Model a rounded edge as one 45° chamfer on the `bevel` strip: two triangles that
  catch the light as a rounding.
- Export a plain material; the sheet is the manifest's `texture`, so the `.glb`
  carries no picture.
- Gate: `cargo xtask model inspect models/<name>` (or `--trim <layout>` on a file
  the manifest does not declare). `tools/blender/trim_doorway.py` is the worked
  example: the two sheets and the doorway.

## Stage 3 — Rig (animated only)

- **Rigid parts:** hierarchy root → parts. `part_report` must say `ok` (≤ 32 nodes).
- **Armature:** auto weights, then `rigid_check` → `snap_rigid` so Blender previews the
  exact in-game result (heaviest group wins). Fix cracks with geometry (an extra loop that
  lets the seam hide inside a joint) or by moving the boundary to a natural seam.
- One skin per file. Non-deform helper bones (IK, poles) are fine while animating;
  `bake_to_deform` before export, and mute constraints afterwards.

## Stage 4 — Animate

- One clip = one action per animated object (`make_clip(name, objects, length, keys)`),
  LINEAR keys, loops closed (last key repeats the first). Then `stash_clips(clips, objects)`
  so the glTF exporter writes **one animation per clip name** merged across parts.
- Keep timing readable at 15–20 fps sampling (`anim_fps` in the manifest).
- Measure what must touch: lowest vertex ≈ 0 on support frames (no floating, no sinking).
- Gate: `clip_sheet` for every clip (side + 3/4, evenly spaced frames).
- Gate: `cargo xtask model inspect <file> --anim [--json]` measures every clip on the
  engine's own posed vertices: **stride speed** and distance per cycle (move the
  character at that speed so its planted feet stay put), **foot slide** (a planted foot
  drifting against that speed in one frame; warns over 2 cm), **lowest point** (warns
  under −0.5 cm) and the feet it found. The editor's **Animation** tab shows the same
  numbers live, with onion skin and a crossfade. A planted foot is the lowest one on the
  floor in a frame; a looping clip's last frame must repeat its first.
- Seen on the engine's sample robot: its walk swings both legs like a pendulum, so the
  "planted" foot travels back and then forward again on the floor (15 cm slide) and dips
  3.6 cm under it — the measurement is right; the art needs a real stance phase.
- **Root motion** (issue #65): a walk that moves its root (the hips) forward with the
  feet planted bakes with `root_motion = ["walk"]`; `model inspect models/x --anim` then
  reports the slide carried by the track (0 for planted feet) beside the constant-speed
  one. Give the root a non-constant speed only if the gait has one; a constant-speed walk
  needs no root motion. The generated `models/strider` (`xtask/src/showcase_assets.rs::
  strider`) solves its legs per key by the law of cosines — the recipe for planted feet.
- **Foot IK**: name the leg joints so the manifest can list them (`ik = { pelvis = "hips",
  left = ["thigh_l", "shin_l", "foot_l"], right = [..] }`, glTF node names); each leg must
  descend hip → knee → foot, and the ankle is the foot joint's origin.
- A console that should skip the skeleton: `cargo xtask model pose models/x --clip walk
  --time 0.3 --name x-pose` (or Animation › Console pose) bakes a static glTF of that
  pose and declares it; point the entity's N64 variant at it (`platforms`).

## Relief edges: let the bake break the outline (#368, ADR 0124)

A stone or brick model keeps straight corners however good its normal map is. Add to its
manifest entry `relief_edges = { material = "materials/stone", width = 0.25, divisions = 6,
angle = 40 }`: the bake cuts the edges sharper than `angle` and pushes them in by the
material's `maps.height` over `relief_mm`.

- Model **plain boxes with UVs**; don't model the notches. The height must tile with the
  same UVs the surface uses, or the notches and the painted joints part.
- A kit part keeps its open edges and `snap.*` socket outlines (`lock = "sockets"` moves the
  open ones). A closed part without sockets has every edge cut, ends and foot included: two of
  them side by side leave a groove (`model inspect` says so), and gaps show under it unless it
  stands into the ground by `relief_mm`.
- Check the cost: `cargo xtask model inspect models/x` prints `relief edges: +N triangles`.
  A console has none unless `divisions` names it: `{ pc = 6, n64 = 2, 3ds = 2 }`.
  For each console it names, the same command prints `on the n64: +N triangles`.
- The count grows fast. Measured with `width = 0.2` (N64 total, 12 triangles without the
  strip; at 1, 2 and 4 divisions): a 1 m box 336 / 1296 / 5040, a 1.4 m box 720 / 2352 / 7728,
  a 3 x 1.2 x 0.4 m wall 1064 / 3544 / 12208. The N64's ceiling is 4000 triangles a frame
  (`Caps::N64.max_tris_per_frame`), so name `n64` at 1 or 2, on few pieces, or not at all.
- Its material may have a `parallax` for the middle: the strip takes the march's place near the
  edges (ADR 0124 §6). Not on a skinned model, which marches whole and tears there (`scene check`
  and `model inspect` warn).
- The height is what the strip reads, not what is drawn: the drawn material needs the same
  `maps.height` (or a normal map of it), or the PC and the Web light the notches as a flat face.

## Buildings

Houses, walls, roofs and stone work follow their own path: **`references/buildings.md`**
(issue #371). The rule in one line: geometry where the outline is read, maps elsewhere. Its
map advice is for the PC and the Web; the consoles draw vertex colors and the base texture.

## Stage 5 — QA gates (mandatory)

1. `orient_mode(True, name)` renders from 6+ angles (incl. top and bottom): **no red**
   visible from outside — Trino culls back faces, red = a hole in game. (Thin cards that
   must show both sides: use a `double_sided: true` material instead of flipping faces.)
2. `turntable` with vertex colors, close-ups of every distinctive part.
3. Animated: `clip_sheet` per clip; `rigid_check` (armature) shows 0 blended vertices.

## Stage 6 — Export and accept

```python
ns["export_glb"](["Robot"], "assets/shared/models/robot.glb")
ns["inspect"]("assets/shared/models/robot.glb", fps=20, once=["wave"])
```

The bake reorders triangles and vertices for the engine's 32-slot vertex cache
(`MeshData::optimize_vertex_order`), so exporter order doesn't matter. Before that,
Blender's order missed the cache on every reference: 210 transforms for 140 vertices.
`model inspect` reports vertices; `perf_budget` reports the transforms (`verts`).

Gate (all must hold, from the `inspect` JSON): `ok: true`; triangle count as planned;
`joints` = expected parts; every planned clip present with the right duration and loop
flag; `size` matches the real-world size (or the fake object it replaces); no warnings
about the origin.

## Stage 7 — Bring it into the game

1. Manifest (`assets/manifest.toml`):
   ```toml
   [models.robot]
   file = "models/robot.glb"
   mirror_x = true        # optional (default false): mirror right-handed glTF into Trino's left-handed world
   anim_fps = 20          # optional (default 15)
   once = ["wave"]        # optional: clips that play once
   anim_compression = true            # optional: ANMC tracks, far less console RAM
   joint_bounds = true                # optional: a box per joint (hit tests on a part)
   events.walk = [{ at = 0.0, name = "foot_l" }]   # optional: timeline events
   ```
   Sockets: add an **Empty** (named `hand_r`, `hinge_a`...), parent it to the bone (Object >
   Parent > Bone), leave it a leaf, and the export keeps it as a marker: the game reads its
   world matrix with `renderer.marker_world(model, "hand_r", anim, &matrix)` (#180, ADR
   0057). Rest-pose offset only (animate a bone, not the empty); no lights or helper empties
   in the export (they would bake as markers); `model inspect` lists what baked.
   Clip logic (which clip when, crossfades, blend by speed) is an animation graph:
   `cargo xtask anim new robot --model models/robot`, then the `animation` skill.
   Replacing a fake object: change only its `file` (or use the editor's *Replace with real
   art* on the model) — the logical path, every scene entity, material and line of code stay.
2. Editor: the model appears in **Assets › Models** with a thumbnail; drag it into the Scene
   view; pick the clip in the Inspector (*Animation*) and preview with the film-strip toggle.
   Give it a material (`Flat` for the faceted look) — materials are text files too.
3. `cargo xtask model inspect` again if anything changed; `cargo xtask test` before commit.
4. Game code: `ModelId::from_path("models/robot")`, pose with
   `ModelParams { anim: Some(AnimRef::new(ClipId::from_name("walk"), time)), ..ModelParams::DEFAULT }`
   — crossfade idle→walk with `AnimRef::new(idle, t).blend_to(walk, t, weight)`.
   Color slots: `ModelParams { palette: Some([skin, hair, top, bottom]), ..ModelParams::DEFAULT }`.
5. Textured model: add `texture = "sprites/<tile>"` to its `[models.*]` entry (UVs from
   `TEXCOORD_0`), declare the sprite (`formats = { n64 = "CI4" }` or `CI8`), or set
   `texture` in a material to swap it per entity.

## Plants (`tools/blender/foliage_models.py`, issue #374)

The engine's grass, fern, ivy and bush are that script's; a rules file
(`assets/foliage/*.foliage.ron`, the `scene-authoring` skill) names them. For a new plant:

- Open leaves of a few triangles with flat vertex colors, no texture: a scatter places
  thousands. Draw them double-sided.
- Root at the origin: the wind bends a vertex by its height above it.
- Custom normals that lean up, so both sides of a blade are lit alike.
- **Leaf flutter** (PC and Web): a float vertex attribute `_FLUTTER` (point domain, 0..1,
  exported with `export_attributes=True`) says what shakes: 0 a stiff stem or a fruit, 1 a
  leaf's tip. It masks the shake only; the lean is still the height's. Without it a vertex
  shakes by its height (all of it above 25 cm). Paint every part of a model that has it: a
  part without the attribute shakes fully. Not for skinned models (they don't sway).
- Ivy and other covers grow flat, their up axis out of the surface (`align: 1`).
- A closed core under a bush's leaf cards hides the gaps between them.
- Manifest: `topology = { allow = ["open-borders", "islands"], reason = .. }`, its own
  asset group, and `origin`.

## Levels of detail: what to leave to the bake (#376, ADR 0132)

`lods = { levels = 3, error = [0.004, 0.012, 0.04] }` on `[models.x]` makes the lighter meshes
(`models/x.lod1..3`) at the bake. Don't model them, and don't thin the model for the distance: model
what is seen near.

- **What goes first** is what is smallest, in metres: chamfers, then displaced edges, the outline
  last. So chamfers and stones that stand out cost nothing far away: model them.
- **Say what must stay** with a float vertex attribute `_LOD` (0..1, exported with
  `export_attributes=True`): 1 is never touched, less makes a point dearer. Paint it on cuts that
  are there only for vertex light (a wall lit by a torch at run time): the bake can't know of the
  torch and takes them away.
- **Parts that meet** keep their open edges (`lock = "borders"`, the default), so neighbors at
  different levels show no gap. That needs the edge to *be* open: a part closed with a cap where it
  meets the next one has no border there. Put a `snap.*` marker on that face, its +Z out of it
  (the kit's socket): the outline in its plane stays. Without one, use `lock = "all"`.
- **Gravel, leaves, shingles:** loose parts under the error go a few at a time, never the heap. A heap
  still costs its triangles far away: end its chain in an impostor or a flat piece by hand.
- **Still model by hand** a level whose shape is another one: a tree that becomes two crossed cards,
  a rig with fewer parts. Write it in the scene's `lod` list, or let an impostor end the chain.
- `model inspect models/x` prints each level: triangles, error and where it starts. A level that
  takes nothing away is told ("no lighter than the one before"): its error is too small for this
  model, whose details are bigger.

## Ground under buildings and roads (`ground_tools.py`, issue #375, ADR 0131)

Trino has no terrain: the ground is a mesh made here. These helpers work on that mesh, its own
source, whatever its transform (scaled, turned, mirrored, split at seams, with shape keys). Only
heights change; UVs, colors, groups and topology stay. No seed: nothing is random.

```python
exec(open(os.path.join(ns["REPO"], "tools", "blender", "ground_tools.py"), encoding="utf-8").read(), ns)

ns["conform"]("Ground", "House", offset=-0.05, dry_run=True)   # the report, nothing changed
r = ns["conform"]("Ground", "House", offset=-0.05)             # level under the walls, eased around
p = ns["scene_path"]("scenes/village.scene.ron", "lane", False, smooth=True)   # an engine path (#338)
r = ns["road"]("Ground", p["line"], width=4.0, closed=p["closed"], repeat=2.0, material="cobbles")
ns["restore"]("Ground", "House")            # that house gone; the road as it would be without it
ns["restore"]("Ground")                     # the heights and weights as they were (ribbons stay)
```

- **A call has a name, and the name is the building or the road.** The mesh keeps each call with
  its arguments (`trino_ground`) and what it moved (`trino_moved`), and every call does them all
  again from the untouched ground, in the order they were first given. So move a house and call
  `conform` again, or change `height`, `margin` or `falloff`: the result is a first run with those
  arguments. A copy of a building under another name is another building. Hand edits stay, outside
  what is levelled. A `.glb` does not carry any of it: the calls live in the `.blend`, and a ground
  a script builds runs them again.
- **Footprint:** the building's objects (the convex hull of where their faces cross
  `slice_at` above the lowest origin; `name` defaults to the first object's), a list of `(x, y)`
  points with `height=` and `name=` (any simple polygon), or nothing: the ground's selected faces
  with `name=`. `below_base` is how far the objects go under their base: a building whose origin
  is its centre shows half its height there, and needs `height=`.
- **Every face that touches the footprint and `margin` is made level**, so the level part is
  as wide as the ground's edges are long: subdivide around a building first (and run again).
  The report's `flat_past_margin` says how far it reached, `gap` what is left under the
  footprint. `mode="raise"` for a garden bed (nothing goes down), `"lower"` for a cut.
- **Read the dry run:** `max_cut`, `max_raise` and `walls_changed`. A retaining wall or a step
  of the ground mesh within `margin` plus `falloff` is eased like any slope. On the old street
  the road's defaults cut 2.57 m and changed 115 wall faces; `margin=0, falloff=0.5` cut 0.59 m.
- **Bridges and ledges stay:** a face more than 2 m over where it would go, with other ground
  under it, is left alone and counted (`overhangs`). A deck with nothing under it in this mesh
  reads as a hill and is cut: make such a bridge an object of its own.
- **A ground in several objects is passed as a list** (`conform(["G_0", "G_1"], "House")`), and
  the same list every time: the level part and its ease are one, so the borders stay together.
  The report warns when a moved vertex is on an open border, which is how a forgotten tile
  shows (at the edge of the world it means nothing).
- **Custom normals stay** (they are the artist's), and then do not fit the moved surface: a ground
  imported from a `.glb` has them. Clear the custom split normals and shade it again if the light
  shows it.
- **Applying the ground's transform** (Ctrl+A) between calls is handled; moving, turning or scaling
  the object keeps the heights with it.
- **Road:** `heights="ground"` follows the untouched ground (averaged over the width); `"path"`
  takes the line's heights, for a ground with no faces under the road. `strip=(v0, v1)` is the
  band of a trim sheet; U follows the slope. `layer`/`channel` is a color attribute weighed to 1
  at the borders (`None`: none). The ribbon is an object of its own, replaced by the next run and
  refused when edited by hand. A ground imported from a `.glb` names its second color set
  `Color.001`: pass that as `layer=`.
- **The ribbon's report:** `clearance` is how far it is over the ground at the closest, `float`
  at the farthest (a road with no skirt shows that gap at its edges: lower `lift`, subdivide, or
  level more with `margin`). A corner's inner edge becomes one point; a bend tighter than half
  the width is refused. **Crossings and junctions are not supported:** `self_overlap_at` and
  `crosses` say where (the ribbons flicker, and each road levels the other's ground).
- **Order:** houses and road in either order. A `conform`'s level ground is a pad that a road
  never moves, and the ribbons are laid again by every call.
- **Weights beside tint:** where the mesh had no color attribute, a white `Color` is made the
  active one first, or the glTF export would write the weights as `COLOR_0` and paint the
  ground black. `export_glb` writes every color attribute (`all_colors=True`, the default), so
  the weights are `COLOR_1`.
- **The engine's path:** `scene_path` runs `cargo xtask scene path <scene> <entity> --json`,
  which places and samples the points as the editor and a game do. Its third argument is the
  ground model's `mirror_x` from the manifest (False unless the entry says so); `within=` names
  the ground's entity when it is not at the origin; `project=` a game's folder outside the engine.
- **Big grounds:** it is Python over every face the calls can reach. ADR 0131 has the times.
- **Collision follows the mesh**, so nothing else is needed (`collision = "visual"`). Bake
  again and look: `scene shot`, or the scene's own harness.

Worked example, on the old street: `tools/blender/old_street_ground_trial.py`. Gates:
`tools/blender/smoke_ground.py` (`cargo xtask blender smoke`).

## Kit parts (issue #370, ADR 0126)

A part of a modular kit (`kits/<name>.kit.ron`) is checked by `cargo xtask kit check`:
- **Footprint and origin:** the origin is the middle of the footprint's floor. The box stays
  within half of the footprint in X and in Blender's Y, and goes up from Z = 0 (a `foundation`
  part goes down, at least the kit's `foundation` meters). A roof's eave needs `overhang`.
- **Sockets** are leaf empties named `snap.<type>` (`snap.side`, `snap.side.001`, `snap.top`),
  parented to the part, on the kit's socket grid. The socket faces out along the empty's
  **Blender -Y** (glTF +Z): turn the empty so -Y points away from the part.
- **Borders untouched:** the open edges at an end must be the same profile on every variant and
  on every part it may join. Model the border first, copy it, and never move its vertices.
- **No faces in one plane** where parts overlap or within a part (1 cm): the N64's depth shows
  it. Close an end with nothing where another part meets it.
- A run's segment is modeled along +X, its origin in the middle of its floor, its two ends at
  exactly half its length. An end piece reaches out along +X from its origin.
- **Two ends that differ** (a roof slope, a gable) get their own socket types (`snap.left`,
  `snap.right`) and a join of one to the other: sockets of one type also meet turned about,
  and `kit check` would hold a slope against one falling the other way.

The worked example is `tools/blender/old_town_kit.py` (`cargo xtask blender old-town`): 18
parts of `kits/old_town.kit.ron`, each wall a plan pushed up so that all ends have one
outline. The building helpers on kit parts:
- `foundation(o, depth)` on a plinth built without a bottom face: the border goes down.
- `age(o, lock=("borders", "sockets", "x"))` after `loops`: the ends a neighbor meets stay.
- `roof_edges` on a guide slab a little narrower than the part, then the tiles joined into
  the part: tiles on the part's own border would reach into the neighbor's. Verge tiles lie
  higher than the eave rows, or their tops share a plane.

## Variants

- **Static prop** (crate, rock, door): stages 0, 1, 2, 5, 6, 7. One object or a merged
  hierarchy — without animations every node merges into one mesh.
- **Animated prop** (windmill, door hinge, elevator): a static body + 1–3 moving parts as
  child objects with pivots at the axes; one clip per behavior. See `windmill.glb`.
- **Character / creature**: rigid parts (N64-authentic, see `robot.glb`) or an armature with
  `snap_rigid`. Idle, walk/run (speed matched to the game's movement speed), action clips.

## Closing

- Record what went wrong and how it was fixed in this skill (or in the game's AGENTS.md).
- Report: what changed (mesh/colors/rig/clips), the `inspect` numbers, what is left, and how
  to see it (editor Scene view, `TRINO_SCENE=... cargo run -p trino-app-pc`).

## Lessons from the old street (2027-01-01, issue #361)

A place made by script, one function per part: `tools/blender/old_street_kit.py` (parts),
`old_street_layout.py` (where they stand), `old_street_scene.py` (writes the prefabs and the scene).

- **Compose in grey first**, from the real cameras. A preview of the scene files in Blender's EEVEE takes
  half a minute; the engine's picture is the one that counts.
- **Seed every irregularity from whole numbers** (`rnd(part, i, k)`), never from `random` or the clock: two
  runs must write the same bytes, or the diff of a `.glb` says nothing.
- **A straight beam, kerb or ridge reads as a box.** Give each one a bend, a twist and a worn edge of its
  own, and let neighbours overlap by 1–2 cm: parts that only touch show a hairline of sky.
- **On a slope, parts that follow the street lean with it** (`pose_on_slope`); upright ones look like teeth.
  Walls stay upright and go down: a foundation 4 m deep hides any slope.
- **Leaves are cards with the normals of a ball** around the plant (`Mesh.leaves`): with each card's own
  normal a bush is half black.
- **A stone that stands out of the wall wears one stone of the texture** (`ONE_STONE`), not a piece of four.
- **Say how many metres one repeat of a texture covers** in one table (`TILE`), and map by it everywhere.
- The N64 takes about 16 repeats of a 64 texel picture to a face (UVs out of range otherwise).

## Lessons from an external project's asset set (2026-10-14, 64 models + 38 console variants)

- **Export and inspect:**
  - export with `export_materials='NONE'` (and `export_vertex_color='ACTIVE'`): Trino
    multiplies COLOR_0 by the material base color, so PBR master materials come out
    double-colored;
  - `inspect` run from inside Blender finds the system cargo: put `~/.cargo/bin` first
    on PATH.
- **QA renders:** Workbench STUDIO light plus Blender 5's AgX view transform darken and
  tint the colors (white cloth renders gray). Use the Standard view transform, FLAT
  light, and a temporary color attribute that applies Trino's formula
  `ambient + (1 − ambient)·max(0, n·l)`.
- **Baked light** (pre-lit meshes drawn `Unlit`, e.g. a roof that is stretched
  non-uniformly): multiply the light factor in display (sRGB) space, then convert to
  linear for COLOR_0. Trino lights display bytes.
- **Geometry:**
  - the "buried face" culling in `castle64_models.py` deletes recessed geometry (a sink
    basin, planter soil): give boxes an opt-out (`occlude=False`);
  - cards and rotated slivers dip a few millimetres below y = 0: snap anything within
    5 mm up to the floor;
  - coplanar details (hair on a head, papers on a desk) z-fight on the N64: stand them
    about 2 cm proud, or cut them into the face;
  - an octagon wheel's lowest point is `r·cos(22.5°)` below its center;
  - world positions are stale until `view_layer.update()`.
- **Code and checks:**
  - `castle64_models.py` runs `main()` on import, so it can't be used as a library;
    copy its Model class;
  - two coincident opposite faces read red in the orientation check: offset them 2 mm.
- **Console variants:** the pipeline resolves `assets/<platform>/<same path>` over the
  master, so low-poly N64/3DS versions need no game code. In one 64-model set they
  cost 44% fewer triangles.


## Lessons from Solid Eleven (2026-10-16, issue #39)

- **A small prop held in a hand (2026-10-19, the referee's card):** draw it at the
  same anchor as the linesman's flag (`FOREARM_R`, 0.3 m along it; `ARM_R`, 0.6 m on
  the consoles) and build it out along the arm's −y. A thin card is seen edge-on
  from the broadcast camera: turn it about the arm (40°) and make it larger than
  life (16 × 22 cm) or it reads as a stick. White vertex colors, tinted per draw
  (yellow or red), 12 triangles: it stays on the RSP. Force the body's arms
  (`Detail::Near`) while it shows: the far console body has none (`Detail::Far` poses
  `mask::NO_ARMS`), and the broadcast camera already shows the referee far;
  `solid_eleven_budget::the_referees_card_stays_on_the_rsp_near_and_far` fails
  without it.

- **One generator, two tiers:** `tools/blender/solid_eleven_models.py`
  (`cargo xtask blender solid-eleven [--only a,b]`) builds console and PC models from
  one table. Keys tagged `@pc` are written as `<name>_hd` and listed with
  `platforms = ["pc"]` in the manifest, so the consoles never load them. `--only`
  takes those `_hd` names.
- **Rigid parts posed from a clip table instead of a skinned rig:** the players are 7
  parts on the consoles (11 on PC), each drawn with a matrix the game computes from
  `render/clips_gen.rs`. `tools/blender/solid_eleven_anim.py` holds the clip table, which
  rigs the Blender preview and writes the Rust table (`--rust`, and `--check` in
  `solid_eleven_layers`). One source keeps the art and the game in step, and a part
  costs one draw with no skinning.
- **Big flat ground under a low camera:** split it into coarse far tiles and fine
  near tiles. One 20 m quad under the camera can leave the N64's RSP (clip band).
- **Rigid parts need a fit test, not eyeballing** (iteration 2: legs out of the shorts,
  arms out of the sleeves, a floating head, all worse in motion). The body is a table
  (`BODY` in `solid_eleven_anim.py`: frustums with skipped faces, a tint, tiers), so
  `render/fit.rs` can pose it through every clip and crossfade and check five rules:
  each part stays attached, its plug (the end inside the parent) stays hidden, no
  holes, nothing sinks into a neighbor of another tint, feet on the turf. Put a joint's
  pivot at the center of the parent's opening (the head pivots at the neck top), make
  the plug a frustum that reaches deeper than the parent's rim at the widest bend, and
  close every face a camera can see in some pose (the boot's back, the hair).
- **The fit test never judges two solids on one joint against each other,** so a part
  that crosses another on its own joint passes unseen. Solid Eleven's hair cap and skull
  were two solids of one head: the forehead and temples showed through the hair for two
  iterations. Make anything that must cover another surface on the same bone (hair,
  a cap, a collar) a part of its own, built **around** the surface: the surface's own
  solids pushed out by a margin (a frustum's sides stay parallel, so the gap holds over
  the top), plus locks that stand off its widest section. Then check it statically
  (`fit.rs` rule 6: every outer face ≥ 2 mm off) and pose every variant through the
  clips at once, with variants never judging each other (`Body::judges`). Look at
  `heads_<tier>.png` / `hair_lineup_<tier>.png` from
  `cargo test --release -p xtask --test solid_eleven_poses head_closeups -- --ignored`.
- **A taper that narrows to a waist needs whatever rides inside it narrowed too:**
  the shorts taper in at the top, and a straight shorts leg on the thigh poked 9 mm out
  of them at the hip (`fit.rs::the_shorts_legs_stay_inside_the_shorts_sides`).
- **Ground every key by forward kinematics, per tier:** the generator computes each
  key's root height from the lowest point of the posed body, once with the PC body
  (`root`) and once with the console body (`lo`); the game also plants the feet per
  frame from generated contact points. Hand-written root heights floated or sank.
- **Lying clips need a pelvis roll,** or the torso goes through the turf; give falls
  and slides a get-up clip, and route a fall to it instead of crossfading to a run.
- **A pose can pass every fit rule and still look wrong:** the slide's hips sat 0.45 m
  up on a straight leg, a flying kick, with nothing poking through. Look at the pose
  sheets (`cargo test --release -p xtask --test solid_eleven_poses -- --ignored`) of
  both bodies: the consoles' legs have no knee, so a folded leg sticks up into the air
  there. Search a pose with the generator's FK (`lowest`, `frames_of`) against what
  should touch the turf, on both tiers, then fit-test it.
- **Generators that write Rust read and write with `encoding="utf-8", newline="\n"`.**
  Windows Python defaults to cp1252. CI's Windows job runs the clip table's
  `--check`, which then saw the em dash in the generated header as drift, on a file
  identical on disk.
- **Merge what's always together:** the advertising boards became part of the stands
  (fewer draws; on the N64, draw count costs more than triangles).
