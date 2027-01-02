# Migrating a Unity game to Trino

[README.md](README.md) is for your hands: what the editor shares with Unity and what each
Unity concept is called here. This page is for a project: how to bring a game that
already exists in Unity over to Trino **as it is**, with the same levels, the same feel
and the same look.

It comes from a study of a shipped Unity 6 (URP) platformer of about 327 thousand lines
of C#, 7 scenes and 16 custom shaders ([#170](https://github.com/vitorjordao/Trino/issues/170)).
Nothing in it is specific to that game.

**Read this first.** Part of the path does not exist yet. Each step says what works
today and what is missing, with the issue that tracks it:

| Mark | Meaning |
|---|---|
| **Today** | The engine does this now |
| **By hand** | No tool: you write or convert it yourself, and the step says how |
| **Not yet** | Needs an engine feature that is an open issue; the step says what to do meanwhile |

## The path at a glance

| # | Step | What you get |
|---|---|---|
| 0 | [Decide what "the same" means](#0-decide-what-the-same-means) | Targets, tolerances, a go/no-go point |
| 1 | [Freeze Unity and record references](#1-freeze-unity-and-record-references) | Numbers and pictures to compare against, while the Editor still runs |
| 2 | [Create the Trino project](#2-create-the-trino-project) | A project that builds for the PC and the Web, pinned to an engine commit |
| 3 | [Bring the content over](#3-bring-the-content-over) | Scenes, models, clips, materials, lights, colliders, audio, text |
| 4 | [Port the code](#4-port-the-code) | The game logic in Rust, rules first |
| 5 | [Port the tests](#5-port-the-tests) | The Unity suites as plain `cargo test` |
| 6 | [Prove parity](#6-prove-parity) | A report that says where the port differs and by how much |
| 7 | [Ship](#7-ship) | Packages for the PC and the Web |

Do steps 0 to 2 in a day. Then build **one vertical slice** (the player in one short
stretch of one level, with its camera, HUD and sound) through steps 3 to 6 before
porting anything else. The slice tells you the two numbers no study can: how fast your
code translates, and how far the result is from the original.

## What ports and what does not

| In your Unity project | In Trino | State |
|---|---|---|
| Pure C# rules (no `Transform`, no `Time`) and their EditMode tests | Rust modules and `#[test]` | **Today** |
| Scenes and prefabs | `scenes/*.scene.ron`, `prefabs/*.prefab.ron` | **Today** out of Unity, as a neutral export (step 3.2); into Trino's files with `cargo xtask unity import` ([IMPORT.md](IMPORT.md)) |
| Modular level kits, level-building scripts | `kits/<name>.kit.ron` over prefabs, with `snap.<type>` empties in the models and runs along a path; `cargo xtask kit check`; Blender helpers in `tools/blender/arch_tools.py` | **By hand**: no importer for a Unity kit ([ADR 0126](../adr/0126-modular-kits.md), [ADR 0127](../adr/0127-building-helpers.md)) |
| Trim sheets | A layout in `assets/trims/`, `tools/blender/trim_tools.py` for the UVs, `cargo xtask trim check` | **By hand** ([ADR 0125](../adr/0125-trim-sheets.md)) |
| LOD Group, mesh simplification | `model.lod`, which `unity import` writes from a LOD Group ([IMPORT.md](IMPORT.md)); or `lods = { .. }` on a `[models.*]` entry makes the levels and `lod: Auto` picks them | **Today** ([ADR 0132](../adr/0132-levels-of-detail-made-by-the-bake.md)) |
| Occlusion culling, Occlusion Portals, building interiors | Cells and portals placed in the scene; `Portal(open: false)` for a shut door and `Cell(exterior: true)` for the street | **By hand**: nothing is computed from the geometry ([ADR 0133](../adr/0133-house-interiors.md)) |
| Inspector fields on scene objects | `props` on the entity: a kind and typed fields, references to other entities | **Today**: `assets/props.schema.ron` says each field's type, range and unit, and the Inspector shows it |
| FBX models | glTF baked to TMDL | **Today**; several materials per model with `submeshes = true` ([#177](https://github.com/vitorjordao/Trino/issues/177), up to 8); set `mirror_x = true` in the manifest so glTF matches the left-handed world |
| Skinned characters | Rigid skeleton, or smooth skinning with 2 weights | Up to 32 joints on every target; **up to 128 joints and 4 weights on the PC and the Web** (`skinning = "smooth4"`, [ADR 0055](../adr/0055-skeleton-tier.md)) |
| Animator Controllers | `assets/anim/*.anim.ron` graphs | **By hand** |
| Humanoid clips | Clips of the model's own skeleton | The Unity export samples every bone (step 3.2); into the model's clips is **not yet** in `unity import` (clips and skinned meshes come in a second part of [#173](https://github.com/vitorjordao/Trino/issues/173)) |
| Bones moved from code, arm IK | Foot IK only | **Not yet** ([#179](https://github.com/vitorjordao/Trino/issues/179)) |
| URP Lit / Unlit materials | `*.material.ron` | **Today**, lit per vertex; per pixel in linear light on the PC and the Web with `linear_light` (ADR 0067), diffuse plus a mirrored three-color sky (ADR 0069) |
| Custom shaders, Shader Graph | Material fields, or baked textures | **By hand**, case by case (step 3.5) |
| Baked lighting, light probes | None | Redo with vertex colors, or keep the look real time |
| Point and spot lights in scenes | The `light` component; `LightPicker` hands the frame its best ones | **Today** (ADR 0088); the importer does not map them yet ([#176](https://github.com/vitorjordao/Trino/issues/176)) |
| `LineRenderer`, `TrailRenderer`, a rope you move every frame | `RibbonWriter` over a dynamic mesh, with `Trail` and `Rope` for the moving ones ([ADR 0058](../adr/0058-ribbons.md)) | **Today** on the PC and the Web ([#192](https://github.com/vitorjordao/Trino/issues/192)); the consoles draw no dynamic meshes, so draw billboards along the trail's points there |
| Box, sphere, capsule, mesh colliders | The same shapes | **Today**; a rotated box collides as its bounding box ([#181](https://github.com/vitorjordao/Trino/issues/181)) |
| Rigidbody player | A character controller (a box), or your own mover over shape casts | **Today** |
| Rigidbody dynamics, joints, cloth | None | Simulate the few you need in the game |
| Coroutines | Timers and sequences in your state | **A recipe** ([step 4.5](#45-coroutines), the cookbook) |
| ScriptableObjects | Typed tables, [`[tuning.*]`](../ASSETS.md#tuning-tables): RON written as Rust constants, live on the PC | **By hand** (the RON); a table's types are checked |
| uGUI built in scenes | `ui/*.ui.ron` screens | **By hand** |
| uGUI built from code, animated | Draw calls from your game | **Today**; `draw_text_fx` (per letter, outline), `set_scissor` and `draw_triangles_2d` on the PC and the Web ([ADR 0062](../adr/0062-2d-text-scissor-triangles.md)), ask `Caps`; the consoles draw the plain text, unclipped |
| TextMeshPro / dynamic fonts | Bitmap fonts baked at one size | **Today**; scalable fonts are **not yet** ([#195](https://github.com/vitorjordao/Trino/issues/195)) |
| AudioClips | WAV masters in the manifest | **Today**, mono; stereo is **not yet** ([#197](https://github.com/vitorjordao/Trino/issues/197)) |
| Audio synthesized at run time | None | Render each sound to a WAV once, in Unity or outside it |
| Localization tables | `assets/i18n/<lang>.ron` | **By hand**: one small converter |
| PlayerPrefs | Versioned saves | **By hand**: write a new format |
| PlayMode tests and bots | The headless test mode | **Today** |
| Terrain details (grass, ferns) and a `WindZone` | `foliage:` rules scattered over an area, painted with the Scene view's brush (B), `environment.wind` for the scene ([ADR 0130](../adr/0130-foliage.md)); the consoles draw merged patches, still | **Today** on the PC and the Web |
| Timeline for a painted cutscene (images, camera moves, subtitles, voice) | `stories/*.story.ron` ([ADR 0136](../adr/0136-story-scenes.md)) | **By hand** |
| Timeline for a 3D cutscene, NavMesh, Terrain | None | Not planned |
| Touch controls with several fingers | `InputState::touches()`, up to five on the PC and the Web ([below](#touch-controls)) | **Today** |
| WebGL build with your own page | The engine's page | **Not yet** ([#201](https://github.com/vitorjordao/Trino/issues/201)) |

## 0. Decide what "the same" means

Three decisions shape everything after them.

**Targets.** Trino runs on the PC, the Web, the Nintendo 64 and the Nintendo 3DS, and the
N64 is the design ceiling. A Unity game was not designed under that ceiling. Port it to
the PC and the Web: your game crate may then use `std`, `Vec` and whatever layer keeps
the code close to the original. A console version is a second project, after parity.

**Tolerances.** The port cannot be bit-identical: Unity's contacts come from PhysX, its
`Mathf` trigonometry is computed in double precision, and its light model is different.
Agree on numbers before you start, or "it does not feel the same" never ends. The ones
the study proposes:

| What | How it is measured | Tolerance |
|---|---|---|
| Tuning numbers | Diff of the exported tables | Empty |
| Positions | World position of every imported entity | 1 mm |
| Math | Vectors recorded in Unity (step 1) | Same bits for algebra, 1 ULP for trigonometry |
| Movement in the air | Trajectory per fixed step, same scripted input | 1 mm per step |
| Movement in contact | The same | 2 cm |
| Camera | Pose per frame | 1 cm and 0.1° |
| Timing of events | Frame of a jump, a landing, a death | 1 frame |
| Image | ΔE2000 and SSIM of the same camera | Per level (step 6) |

**A go/no-go point.** The vertical slice. Write down now what result would make you stop.

## 1. Freeze Unity and record references

Everything here needs the Unity Editor running, so it has a deadline: the day the
Editor version is uninstalled, or the project stops opening, the references can no
longer be recorded. Tag the commit you record from.

1. **A baseline.** Frame time, draw calls, triangles, memory, load time and package size
   per level, on the machines you ship for.
2. **Math vectors.** An EditMode test that writes inputs and outputs of every engine
   function your rules call (`Mathf.SmoothDamp`, `Quaternion.Euler`, `AnimationCurve.
   Evaluate`, `System.Random`…) to JSON. This is how you validate step 4.2 without
   reading Unity's source.
3. **Trajectories.** A PlayMode test that drives the player with scripted input through
   a list of manoeuvres and writes position, velocity and state per `FixedUpdate`, and
   the camera per frame.
4. **Pictures and sound.** Fixed camera posts per level, a card of every material, every
   UI screen in every language, the audio output in a few fixed situations.
5. **Bot timelines.** If you have bots that finish a level or a boss fight, record what
   they did and when.
6. **The content export** (step 3).

Commit the references to the new repository. From here on nothing in CI needs Unity.

## 2. Create the Trino project

```
cargo xtask new my-game --standalone ~/games/my-game \
    --git https://github.com/vitorjordao/Trino --rev <commit>
```

A standalone project depends on the engine at one commit. Move the commit on purpose,
never by accident: a port compares against recorded numbers, and an engine change under
it looks like a regression of yours.

Inside the project `cargo trino <command>` runs the engine's tools on it (`cargo trino
scene check`, `cargo trino build web`). [LEARNING_PATH.md](../LEARNING_PATH.md) walks
through the rest.

A layout that worked for the study's plan, for a large port:

| Crate | Holds | Depends on |
|---|---|---|
| `umath` | Math with Unity's exact meaning (step 4.2) | `trino-core` |
| `rules` | The pure rules and their tests, one module per C# file | `umath` |
| `data` | Tuning tables converted from ScriptableObjects | `umath` |
| `ukit` | Objects with a lifecycle, a transform hierarchy, the frame loop (steps 4.3, 4.4) | `umath` |
| `play`, `shell` | Behaviours; services, UI, save, audio | the four above |
| `game` | `impl Game`, scene changes | `play`, `shell` |

One crate also works. Check early that the PC's hot reload accepts your layout.

## 3. Bring the content over

### 3.1 Coordinates

Unity and Trino use the same frame: **Y up, metres, +Z forward, +X right, left-handed**
(pinned by `world_handedness_is_left_handed_x_right_y_up_z_forward` in `trino-core`).

- **Positions and scales copy.** No axis swap, no sign change. Keep the hierarchy: both
  engines compose `T·R·S` down the tree, so a non-uniform parent gives the same shear.
- **Negative scales (triangles inside out, winding).** Unity flips the culling of a mirrored
  object by itself. So do the PC and the Web (`Caps::any_scale`,
  [ADR 0081](../adr/0081-any-scale-and-mirror.md)): remove any winding fix the port carries for
  them (two indices swapped under a negative determinant, a second reversed mesh), or the model is
  wound twice and shows its inside. The N64, the 3DS and the PC's console profiles don't: there
  the game **still** reverses it by hand. One code for both:

  ```rust
  let by_hand = m.mirrors() && !r.caps().any_scale;
  let model = if by_hand { DOOR_REVERSED } else { DOOR };
  r.draw_model_matrix(model, &m, Material::VertexLit, &params);
  ```

  Vertices your code mirrors itself and draws with a plain matrix need reversing everywhere.
- **Rotations change representation.** Unity stores a quaternion and shows Euler angles
  applied Z, then X, then Y. A scene's `rot` is Euler degrees with `R = Rz·Ry·Rx`. Never
  copy Unity's Euler angles: they match only for a rotation about one axis. From Unity's
  local quaternion `(x, y, z, w)`:

```
m00 = 1 − 2(y² + z²)    m10 = 2(xy + zw)    m20 = 2(xz − yw)
m21 = 2(yz + xw)        m22 = 1 − 2(x² + y²)
m11 = 1 − 2(x² + z²)    m12 = 2(yz − xw)

b = asin(clamp(−m20, −1, 1))
if |m20| < 0.99999:   a = atan2(m21, m22)     c = atan2(m10, m00)
else:                 a = atan2(−m12, m11)    c = 0
rot = degrees(a, b, c)
```

- **Cameras:** `eye` is the position, `target` is the position plus the rotated +Z, `fov`
  is vertical degrees in both engines.
- **Directional lights:** `dir` is the rotated +Z (where the light points).
- **Audit, do not trust.** After writing a scene, load it back, compute every entity's
  world matrix and compare with Unity's `localToWorldMatrix`. One millimetre, or the
  conversion has a bug.

### 3.2 Scenes and prefabs

The saved scene is the reference, not the editor script that generated it: a generated
scene has usually been fixed by hand since.

The path is a pair of tools, and the first one exists.

**Today:** the Unity exporter (`tools/unity/exporter/`, a package you add to the Unity
project by path) writes, in batch mode, what only the Editor can resolve: prefab
instances expanded with their overrides, meshes built from code, Humanoid clips sampled
per bone, every serialized field, materials, textures, audio and the project settings.
The result is a neutral folder of canonical JSON and binaries that repeats byte for
byte ([EXPORT_FORMAT.md](EXPORT_FORMAT.md)):

```
Unity -batchmode -projectPath /abs/path/to/UnityProject \
      -executeMethod Trino.UnityExport.Exporter.Run \
      -trinoExportOut /abs/path/to/export -quit -logFile /abs/path/to/export.log
cargo xtask unity check-export /abs/path/to/export
```

`check-export` reads the export without Unity and holds it to the format: every
reference resolves, every world matrix is its parent's times its local one, every mesh
and clip has the counts its document says. Install, options and troubleshooting are in
[tools/unity/README.md](../../tools/unity/README.md).

`cargo xtask unity import <export> --project <dir> [--rules rules.ron]` then turns that
export into Trino's files: scenes, prefabs (kept as instances when their overrides fit),
models split per submesh, materials, textures, colliders, the environment, and a report
with a 1 mm audit of every entity's position, a per-scene budget and the classes that have
no rule yet ([IMPORT.md](IMPORT.md)). **Not yet** in that command: skinned meshes, clips and
controllers, audio. Those parts of the export are plain JSON, and the `trino-unity` crate
(`crates/unity`) reads them for your own converter.

Why not read the `.unity` YAML directly: it works for a flat scene of imported models. It
does not for prefab overrides (a list of property paths against another file), for
procedural meshes stored in `.asset` files, or for Humanoid clips.

**By hand, today,** for a small scene: write the `.scene.ron` from a list of objects
your own Editor script prints (name, parent, local position, quaternion, scale, model),
converting rotations as above. The format is in [ASSETS.md](../ASSETS.md), and
`cargo trino scene check` validates it.

What a prefab instance can override is narrower than in Unity: a part's place, `material`,
`tint`, `visible`, `props` by key, shadow and collider (another one, or none). Unpack an
instance that overrides more. (`unity import` unpacks one that moves a part too, for now.)

### 3.3 Models

1. Export each model to glTF (`.glb`). From an FBX, Blender is the usual route.
2. Declare it in `assets/manifest.toml` with `mirror_x = true`:
   ```toml
   [models.<name>]
   file = "models/<name>.glb"
   mirror_x = true
   ```
   glTF is right-handed while Trino's world is left-handed (the same reason Unity's FBX
   importer negates X). `mirror_x = true` negates X (`S = diag(-1, 1, 1)`) at bake time —
   positions, normals, triangle winding, skeleton inverse-bind matrices (`S·M·S`), joint
   translations and quaternions `(x, -y, -z, w)`, clips, bounds and collision meshes — so
   the master needs no external mirroring script.
3. Check it: `cargo trino model inspect models/<name>` (or pass `--mirror-x` on a raw file).

Limits to plan for:

| Unity | Trino today | Do |
|---|---|---|
| Several materials on one mesh | Submeshes: one range per glTF material, up to 8, each with its own texture and surface | `submeshes = true` and `textures = { .. }` on the model in the manifest, `materials: [..]` on the entity's `model`, in the order of the mesh's material slots (`cargo xtask model inspect` lists them) |
| 4 bone weights, any bone count | 32 joints; each vertex follows one, or 2 with `skinning = "smooth"`. On the PC and the Web: 128 joints and 4 weights (`skinning = "smooth4"`) | For the N64 and the 3DS reduce the rig (a `platforms` variant, ADR 0009); the console bake of a bigger one refuses with the model, the limit and the variant key |
| Meshes built from code in the Editor | Nothing reads them | The Unity export holds them as geometry (step 3.2); into a model: `cargo xtask unity import` ([IMPORT.md](IMPORT.md)) |
| Empties used as sockets | Baked as named markers on their joint (`MRKR`): `Renderer::marker_world(model, name, anim, &matrix)`; per-part boxes with `joint_bounds = true` (ADR 0057) | Name the empty after the Unity transform and keep it a leaf under its bone |
| Blend shapes | None | Bake to clips, or drop |
| Static batching (the `Static` checkbox), `Mesh.CombineMeshes` | `static: true` on the entity, inherited: the bake merges the pieces per platform ([ADR 0134](../adr/0134-static-merging-and-proxies.md)) | Mark what never moves, hides or is looked up; `cargo xtask scene budget` shows the draws before and after |
| HLOD, `LODGroup` on a parent | `proxy: Auto`, `At(meters)` or `Model("models/x", meters)` on the building's root | Mark the building `static` and give its root the proxy |

### 3.4 Animation

- **Clips** travel in the model's `.glb`. A Unity **Humanoid** clip is stored as muscle
  curves that only Unity evaluates: every bone's local transform has to be sampled per
  frame in the Editor. The Unity export (step 3.2) does that for each clip an Animator
  plays on a rig (`samples` in its clip documents, [EXPORT_FORMAT.md](EXPORT_FORMAT.md)
  §8.2); writing them into the model's `.glb` is **not yet** in `cargo xtask unity import`
  (skinned meshes and clips are the second part of #173).
  The skeleton is the same, so there is no retargeting.
- **Animator Controllers** become animation graphs (`assets/anim/<name>.anim.ron`):
  states, parameters, transitions, 1D and 2D blends, layers with masks, clip events.
  Rewrite them by hand and run `cargo trino anim check`. A controller that is only a
  set of states played by name from code ports in minutes.
- **Bones written from code** (a jaw, wings, squash and stretch, arms reaching a grip)
  have no equivalent yet ([#179](https://github.com/vitorjordao/Trino/issues/179)).
  Until then, draw a rigid character as separate models your game places, one per part.

### 3.5 Materials and shaders

There is no shader code. A material is a `*.material.ron` file whose fields every target
evaluates. Start with the built-in shaders, which are most of a project:

| URP Lit / Unlit property | Field | State |
|---|---|---|
| Base color, base map | `tint`, `texture` | **Today** |
| Unlit | shading `Unlit` | **Today** |
| Smoothness | `gloss` (highlights from local lights) | **Today** |
| Emission up to 1 | `emissive` | **Today** |
| Emission above 1 (HDR, feeding bloom) | `emissive` and `emissive_strength` (up to 15.9; PC and Web, the consoles draw the color alone) | **Today** |
| Metallic | `metal` (0 to 255, PC and Web); its highlights need `gloss` | **Today** |
| Tiling and offset | In the mesh's UVs | Bake into the mesh |
| Scrolling UVs from a script | `uv_scroll` (repeats per second, the whole draw), on the clock of `set_water` | **Today** |
| Texture wrap mode Clamp | `wrap: Clamp` | **Today** (both axes at once) |
| Decal, or an offset that avoids z-fighting | `decal: true` on a quad in the surface's plane | **Today** |
| Decal Projector (URP/HDRP) | `decal: Some((material: .., size: ..))` on an entity, or drop a `decal: true` material on a wall in the editor. Cut into a mesh at the bake, on every target ([ADR 0129](../adr/0129-projected-decals.md)) | **Today**, on static surfaces; no run-time decals, none on characters |
| Normal map, its strength | `maps: (normal: "sprites/x_n", normal_scale: 1.0)`, the sprite with `kind = "normal"` (PC and Web, [ADR 0121](../adr/0121-surface-maps.md)) | **Today**; `unity import` writes it. On a console `bake_light` puts its shade in the color |
| Metallic map, smoothness in its alpha, occlusion map | `maps: (orm: "sprites/x_orm")`: occlusion, roughness, metalness in one picture with `kind = "orm"` (`cargo xtask texture pack-orm`) | **Today**; `unity import` packs it |
| Height map | `maps: (height: "sprites/x_h", relief_mm: 20)` tilts the light where there is no normal map; `parallax: (depth_mm: 40)` reads the textures where the view meets the height (URP's Parallax node, HDRP's per-pixel displacement) | **Today** (PC and Web) |
| Displacement or tessellation on a stone or brick surface | `relief_edges` on the model: the bake cuts its sharp edges and pushes them in by the height ([ADR 0124](../adr/0124-relief-that-breaks-the-outline.md)); the middle of a face stays flat | **Today** for edges (a bake, not a shader) |
| Detail maps | `detail` (a color, multiplied); layers in the file (`layers: (slots: [..])`) | **Today**; no detail normal map |
| Transparent, additive | Tint alpha below 255, `blend: Add` | **Today** |
| Transparent, multiply | `Blend::Multiply` in code (PC and Web, [ADR 0085](../adr/0085-cutoff-back-faces-multiply.md)); not in material files. The consoles draw it as alpha | **Today** |
| Alpha clipping, its threshold | A mask is cut at one half; `Renderer::set_alpha_cutoff` before the draw sets another, and the mapped shadow gets the same holes (PC and Web) | **Today** |
| A texture written by a script (`Texture2D.SetPixels32` and `Apply`) | `Renderer::write_texture` with a version ([ADR 0086](../adr/0086-runtime-textures.md), PC and Web); no mipmaps | **Today** |
| Render face: Both | `double_sided` | **Today** |
| Render face: Back (an outline by an inverted hull) | `Renderer::set_back_faces(true)` before the draw, `false` after it (PC and Web) | **Today** |

Then take each custom shader and ask, in this order:

1. **Does an existing feature draw it?** A sky gradient is an `Unlit` dome with the
   gradient in vertex colors. A flag in the wind is a dynamic mesh your game moves. A
   light shaft is an additive cone. A bubble whose look does not depend on the view angle
   is a billboard. Water is `water:`. Blended ground is surface
   layers, weighed by a mask or by the mesh's vertex colors. Fog bands are the
   atmosphere.
2. **Is it a material feature other games would want?** Then it is a named field with a
   tier per platform, and an issue. The study produced these: flat-toned water
   ([#189](https://github.com/vitorjordao/Trino/issues/189)), layers weighted by vertex
   colors with world and triplanar projection ([#188](https://github.com/vitorjordao/Trino/issues/188)),
   a silhouette behind a waterfall ([#190](https://github.com/vitorjordao/Trino/issues/190)),
   a CRT screen ([#194](https://github.com/vitorjordao/Trino/issues/194)).
3. **Does the result depend only on where the piece sits?** Then bake it: compute the
   shader's UVs and masks once per placed piece and write them into the mesh and a
   texture ([#191](https://github.com/vitorjordao/Trino/issues/191)).

Vertex painting on placed objects (Polybrush, a paint tool writing per instance) is the
editor's brush (B in the Scene view) or `cargo xtask paint fill`: dirt, occlusion, wet and
a palette entry per vertex of each placed instance, over the automatic masks
(`auto_masks`), with the mesh shared (ADR 0128).

In the study 8 of 16 shaders fell in the first group, 6 in the second and 2 in the third.

### 3.6 Light and post-processing

This is where a URP game differs most, so measure it first.

- **The model.** Trino's base light computes the sun and the ambient per vertex, into
  8-bit colors. URP computes them per pixel in linear light, in HDR. On the PC and the Web
  turn on the scene's `linear_light` (`Renderer::set_linear_light`, ADR 0067): sun, ambient,
  lamps and the shadow's share, per pixel, in linear light, with an HDR sun. The
  sun's and the lamps' highlights are not PBR, so shiny surfaces still differ. The
  consoles ignore it: keep `light` tuned for them.
- **Transparency.** A Unity project in linear color space mixes translucent materials, UI and
  text in linear light; Trino mixes encoded values unless asked. On the PC and the Web turn on
  the scene's `linear_blend` (`Renderer::set_linear_blend`, ADR 0068): 3D, 2D and text have a
  switch each. Keep the alphas as they were in Unity. The consoles ignore it, so a faint panel
  needs a stronger alpha there.
- **Render queues and full alpha.** A material that is transparent by its state (`ZWrite Off`,
  queue 3000) and full in alpha gets `DrawFlags::BLEND`; no more clamping to 254. Its queue or
  sorting order becomes `ModelParams::with_order(-8..=7)`, compared before the distance as
  Unity does, but **only inside one batch**, not over the whole camera. Three calls between two
  draws end the batch, and the second is then over the first whatever their orders:
  - any 2D draw (`fill_rect`, a sprite, text);
  - any `set_camera`, even with the camera already set;
  - a `set_linear_blend` that changes `scene`.

  Set the camera and the blend once, draw all the translucent 3D, then the 2D. A change of light,
  lamps or scissor is fine. (So are a change of screen and a render target, which are pictures of
  their own.) PC and Web ([ADR 0082](../adr/0082-blend-and-order.md)); set in code, not yet in
  material files.
- **Environment reflections.** `reflection: 1.0` under `linear_light` mirrors a sky of three
  colors (ADR 0069). Read them from the source's skybox straight up, at the horizon and
  straight down, in linear light, multiply by its reflection intensity and write them as
  `surroundings: Gradient(..)`. A material's smoothness is its `gloss`, its metallic its
  `metal`; the importer writes both. Add `grazing: 1.0` and `metal_shine: 1.0` for rims and
  metal highlights closer to the source's (ADR 0083).
  A skybox with a thin bright horizon doesn't fit three colors: write it as a function of the
  height, bake a `SkyTable` from it at the load, where `caps().linear_light`, and push it every
  frame (ADR 0089).
  There are no cube maps and no reflection probes.
- **Ambient.** Unity's gradient ambient has three colors; `linear_light`'s
  `ambient: Trilight(..)` takes them (the base `light` has two, sky and ground). Unity
  turns the three colors into harmonics first, with a projection of its own: measure it
  (light a white sphere with the ambient alone and read a few normals) and pass the
  coefficients as `Sh` when `Trilight`'s gradient isn't close enough.
- **Lamps.** `falloff: InverseSquare` under `linear_light` is a windowed `1/d²`; the
  default is the engine's `(1 − d²/r²)²`. `cone: Smooth` or `cone: Squared` picks how a spot fades
  toward its outer angle (ADR 0089); by default each falloff has its own.
- **Transparent surfaces that receive shadows.** Call `set_translucent_shadows(true)` around them,
  under `linear_light` (ADR 0089); by default they take the full sun.
- **Shadow cascades and distance.** URP's Shadow Distance is `environment.shadows.distance`;
  its Cascade Count is `cascades` (1 to 4, or 0 for the player's quality preset) with one
  `cascade_split` instead of a split per cascade (0 even, 1 logarithmic; ADR 0135). The
  scene player, exported code and baked scenes all keep it. PC and
  Web only: the consoles draw blobs and planar shadows.
- **Point and spot lights** are the `light` component (GameObject › Light, ADR 0088). A frame gets
  8 on the PC and the Web, 4 on the 3DS and 2 on the N64, whatever the scene has: keep a
  `LightPicker` and call `pick` and `apply` each frame. Unity's angles are the whole cone's;
  Trino's `inner` and `outer` are half of them. Two of them can cast a shadow, on the PC and the
  Web. There is no culling mask.
- **Baked lightmaps and probes** do not exist. Bake the light into vertex colors in
  Blender, or keep the scene real time.
- **Post-processing** lives in the scene's settings: bloom, vignette, color grading by
  LUT, SSAO and a tonemap (`Reinhard`, `Aces`, `AgX` or `Neutral`). `Neutral` is Khronos's
  published PBR Neutral, not Unity's curve of the same name: compare before you pick it.

### 3.7 Colliders

| Unity | Scene collider | Notes |
|---|---|---|
| `BoxCollider` | `Box(size: ..)`, `offset` | `size` is the full size and `offset` the center, as in Unity |
| `SphereCollider`, `CapsuleCollider` | The same shapes | A capsule stands on Y |
| `MeshCollider` | `Mesh("models/<name>")` | With `collision = "visual"` or `"auto-hull"` on the model |
| A slope made of a rotated box | `Ramp` | |
| `isTrigger` | `trigger: true` on the collider, read with `TriggerTracker` | |
| Layers and the collision matrix | Layers (`cargo trino physics layers`) | |

A **rotated box** collides as its world bounding box today
([#181](https://github.com/vitorjordao/Trino/issues/181)). Convert it to a ramp when it
is one, or to a mesh collider of 12 triangles.

Then prove the floor is the floor: cast rays down on a 0.5 m grid along each level in
both engines and compare the heights. A 5 mm step changes a jump.

### 3.8 Audio

- Every sound and track is a **WAV master** declared in the manifest (`[sounds.*]`,
  `[music.*]`). Stereo is averaged to mono ([#197](https://github.com/vitorjordao/Trino/issues/197)).
- If the Unity project only has Ogg or MP3, go back to the originals: decoding and
  encoding again loses quality twice.
- Sounds your game **synthesizes at run time** must become files. Run the synthesis code
  once, outside the game, and write one WAV per sound and variant.
- Mixer groups map to buses (music, sfx, voice, ambience, ui) with ducking and a
  low-pass. A high-pass, pausing one bus and panning music are in
  [#198](https://github.com/vitorjordao/Trino/issues/198).

### 3.9 UI

- A UI laid out in scenes ports to `ui/*.ui.ron` screens: overlays, stacks, grids, lists
  and scroll boxes, focus navigation, safe areas, text keys. Check with `cargo trino ui
  check` and look with `cargo trino ui shot`.
- A UI **built from code** with its own animation (springs, tilted letters, comic
  panels) ports better as code: draw it from your game with sprites and text, and keep
  the layout math, which is pure and portable. Shapes Unity generated into textures at
  run time become PNGs a tool bakes with the same math.
- A sprite imported with the Bilinear filter mode draws that way with
  `SpriteParams::filter: TexFilter::Bilinear`, on the PC and the Web; the default reads the
  nearest texel ([ADR 0070](../adr/0070-sprite-filter.md)). Art that is opaque to the edge of
  its region keeps a stepped outline when it is turned: leave a transparent texel around it.
- Text bakes at one pixel size and draws crisp at integer scales. For a UI with a
  continuous scale, bake the sizes you use, until scalable fonts
  ([#195](https://github.com/vitorjordao/Trino/issues/195)). Outlines and per-letter
  transforms are `draw_text_fx`, on the PC and the Web
  ([ADR 0062](../adr/0062-2d-text-scissor-triangles.md)).
- Unity's built-in font (`LegacyRuntime.ttf`) belongs to Unity. Replace it.

### 3.10 Localization and saves

- Convert your string tables to `assets/i18n/<lang>.ron` with stable ids. If your tables
  are keyed by the source-language text, generate the ids and keep a map for the code
  translation. `cargo trino i18n check` finds missing keys and glyphs.
- `PlayerPrefs` has no equivalent. Write a versioned save struct with a migration path,
  and give checkpoints and collectibles stable ids (a hierarchy path does not survive
  the import).

### 3.11 Inspector fields

A Unity level is geometry plus hundreds of numbers typed into Inspectors: this patrol's
speed, that vine's length, which door this key opens. In Trino these are an entity's
`props` (ADR 0053): one `kind` (the name of the script that reads them) and typed fields.

**Unverified:** this mapping was written from the two engines' data models, not checked
against a real Unity project. Expect the first port to find types and cases it does not
list; send what it finds back to this section.

```ron
props: Some((
    kind: "patrol",
    fields: [
        (key: "speed", value: F32(1.5)),
        (key: "end", value: Entity("gameplay/patrol-end")),
        (key: "waypoints", value: Vec3s([(0.0, 0.0, 0.0), (4.0, 0.0, 2.0)])),
    ],
)),
```

| Unity Inspector field | `PropValue` |
|---|---|
| `int` / `float` / `bool` / `string` | `I32` / `F32` / `Bool` / `Text` |
| `Vector2` / `Vector3` | `Vec2` / `Vec3` |
| `Color32` | `Color` (four bytes, r g b a): 1:1 |
| `Color` (floats, often HDR above 1) | `Color`, **lossy**: clamp each channel to 0..1 and round it to 8 bits, so an HDR intensity is lost. Keep it as an `F32` next to the `Color` when the game needs it |
| a clip, texture, mesh or sound reference | `Asset("path/without/extension")` (a path the manifest declares: `scene check` refuses any other) |
| a **prefab** reference | **Not** an `Asset`: prefabs are flattened at the bake and the game has no handle to instantiate one. Use an `Entity` that points at a part of the scene made from that prefab, or a `Text`/`I32` key into a table in the game that spawns it |
| a ScriptableObject reference | No equivalent: use an `I32` or `Text` key into a table (step 4.6) |
| a `GameObject`, `Transform` or component reference in the same scene | `Entity("path/from/the/scene/root")` |
| `List<T>` / `T[]` of the above | the plural: `F32s`, `Vec3s`, `Entities`, ... |

- **References are name paths, resolved to a node index at the bake.** The path is the
  entity's name from the scene root, with a prefab instance's root name inside it
  (`lamp-1/lamp/bulb`). Inside a prefab, `./post` is the part of *this* instance, and `.`
  the instance's root. `""` is unset. A reference that finds nothing, finds two entities
  or points at something the scene does not export is a `cargo xtask scene check`
  error that names the entity. Unity's references survive a rename and these do not
  (`scene check` tells you the next time it runs), so give the entities you point at
  stable, unique names.
- **A GameObject with several scripts has one `kind`.** An entity has one `props`. Give
  each script its own child entity (a name like `Door/lock`, `Door/hinge`) with that
  script's `kind` and fields, and point at the child when another entity needs it; or,
  when the scripts are one behaviour in the game, merge their fields under one `kind`
  with a prefix per script (`lock_open`, `hinge_speed`). Do not rely on the order of two
  kinds on one object: there is none.
- **A `GameObject` or component reference** both become the node's index: the referenced
  component's type is lost, so the game must know what lives there.
- **Types with no field type, and what to do:**

  | Unity type | In Trino |
  |---|---|
  | `long`, `ulong` | two `I32` (high, low), or `Text` if it is an id |
  | `uint`, `byte`, `short` | `I32` (check the range) |
  | `double` | `F32` (precision is lost; keep large coordinates relative to an entity) |
  | `Vector2Int`, `Vector3Int` | `Vec2`, `Vec3` (exact below 2^24) |
  | `Vector4`, `Rect`, `Bounds` | `F32s` (4 floats; 6 for `Bounds`: center, size) |
  | `Quaternion` | `Vec3` of Euler angles in degrees, or place the entity: its transform already carries rotation |
  | `LayerMask` | `I32` holding the bits; Trino's layers are not Unity's, so map each bit |
  | `AnimationCurve`, `Gradient` | `Vec2s` of (time, value) keys (tangents are lost), or a table in the game |
  | an array of structs | one list per member (struct of arrays), all the same length |
  | a ScriptableObject reference | a key into a table in the game (above) |
  | `enum` | `I32`, or `Text` when the name matters |
- **A prefab instance's override cannot add keys.** It sets the value of a key the prefab
  part already has, with the same type. A Unity instance that adds a component, or a field
  the prefab never had, needs that field in the prefab first (give it a default there).
- **A reference to something in another scene** has no equivalent: write the other scene's
  name and the entity's name as two text fields and resolve them when the scene loads.
- **A field's type is checked** against the other entities of the same kind: a `speed` that
  is `F32` on one patrol and `I32` on another is an error. Prefab instances override a
  value by key, of the same type.
- **In the game:** `baked.props(node)` returns a reader (`get_f32("speed")`,
  `get_ref("end")`, `get_list("waypoints")`), with no allocation. A missing or
  differently typed key is `None`: choose the default in the game. Read the fields once,
  when the level loads, into your own fixed arrays (ENTITIES.md, Authored data).
- **Importing:** `cargo xtask unity import` writes them from a Unity scene: a rules file
  maps each of your classes to a `props` kind ([IMPORT.md](IMPORT.md#the-rules-file)).
- **`[Range]`, `[Tooltip]` and a default** go in `assets/props.schema.ron`
  ([ASSETS.md](../ASSETS.md)): each kind once, with its fields. The Inspector shows them, and
  `OnDrawGizmosSelected`'s usual radius, box or path is a field's `gizmo`. Without the file,
  the first entity of a kind defines each key's type, and `scene check` reads every scene to
  refuse a kind whose key has another type in another one.
- Nested structs, enums and `UnityEvent`s are not a field type: use one field per member,
  an int for an enum, and a game-side table for events.
- **From a Unity project:** the Unity export (step 3.2) already holds every serialized
  field of every component, with its references resolved. Read the values from there
  instead of writing an Editor script per game; `cargo xtask unity import` does it by a
  rules file ([IMPORT.md](IMPORT.md#the-rules-file)).

## 4. Port the code

### 4.1 Rules first

Port, do not rewrite. Keep one Rust file per C# file, with the same names in
`snake_case`, so a reviewer reads the two side by side.

Start with the classes that touch no `Transform`, no `GameObject`, no physics and no
`Time`: jump arcs, pendulums, patrol brains, boss patterns, layout math. They port
almost mechanically, their EditMode tests port with them (step 5), and they carry the
game's balance. In the study that was 253 files with 1,501 test cases.

When a ported test fails, the difference is real: fix the port or write down why the
expected value changed. Never change it silently.

### 4.2 A math layer that means what Unity means

Do not map `Mathf` to the nearest function with the same name. Write a small crate with
Unity's meaning and validate it against the vectors of step 1:

| Unity | What bites |
|---|---|
| `Mathf.Lerp`, `Vector3.Lerp`, `Quaternion.Slerp` | `t` is clamped to 0..1; the `Unclamped` variants are not |
| `Mathf.SmoothStep(a, b, t)` | Clamps `t`, then interpolates |
| `Mathf.Sign(0)` | 1, not 0 |
| `Mathf.RoundToInt` | Rounds half to even |
| `Mathf.SmoothDamp` | A critically damped spring with its own approximation of `exp`, a speed cap and an overshoot guard |
| `Mathf.Sin`, `Cos`, `Atan2`… | Computed in double precision and converted; the core's fast approximations differ |
| `Quaternion.Euler` | Z, then X, then Y, in degrees (`EulerOrder::Zxy`, in radians, in the engine) |
| `Vector3.normalized` | Returns zero below a length of 1e-5 |
| `AnimationCurve.Evaluate` | Cubic Hermite, tangents scaled by the key interval, weighted keys, wrap modes |
| `System.Random(seed)` | .NET's subtractive generator: a level generated from a seed needs the same one. The core's `Rng` is SplitMix64, not .NET's: a port that must reproduce a seeded level keeps its own generator |

Use `Vec2` and `Vec3` from `trino-core` so nothing converts at the renderer's border.
The core has the general-purpose helpers ([#183](https://github.com/vitorjordao/Trino/issues/183),
[ADR 0052](../adr/0052-core-math-curves-gradients.md)), written from the published
definitions. They do **not** promise Unity's bits, so a port that is held to recorded
trajectories keeps its own layer and validates it against the vectors of step 1. Where
they differ:

| Unity | The engine | Where it differs |
|---|---|---|
| `Mathf.Lerp`, `Vector3.Lerp` | `scalar::lerp` (clamped), `scalar::lerp_unclamped` | none in meaning |
| `Mathf.InverseLerp` | `scalar::inverse_lerp` | clamped to 0..1; an empty range (`a == b`) gives 0 |
| `Mathf.MoveTowards`, `MoveTowardsAngle`, `DeltaAngle`, `Repeat` | `scalar::move_towards`, `move_towards_angle`, `delta_angle`, `repeat` | **radians**, not degrees (`scalar::DEG_TO_RAD`, `RAD_TO_DEG`) |
| `Mathf.Sign(x)` | `scalar::sign` | the same: 1 for 0 and for `-0.0` (not `f32::signum`) |
| `Mathf.SmoothDamp` | `scalar::smooth_damp` | the same critically damped spring, a speed cap and an overshoot guard, but `e^-x` is the reciprocal of a degree-6 polynomial and the step is the exact solution: about three digits of agreement, and the same answer for one big `dt` or many small ones |
| `Quaternion.Euler(x, y, z)` | `Quat::from_euler(EulerOrder::Zxy, Vec3::new(x, y, z))` | **radians**; Zxy is Unity's order (Z, then X, then Y, about the fixed world axes). `EulerOrder::Xyz` is the matrix path's (`Mat34`'s) |
| `Quaternion.eulerAngles` | `Quat::to_euler(EulerOrder::Zxy)` | radians (the middle angle, X, in `[-pi/2, pi/2]`, the others in `[-pi, pi]`), not Unity's `[0, 360)`; at gimbal lock the first angle is 0 and the third takes the rest; within about `3e-4` rad of the lock the angles are less exact |
| `Quaternion.AngleAxis`, `LookRotation`, `FromToRotation`, `Inverse`, `Angle`, `* Vector3` | `Quat::angle_axis`, `look_rotation`, `from_to`, `inverse`, `angle`, `rotate` | radians; `look_rotation` has Unity's frame (+Z forward, +Y up, +X right); `angle` is the short way, in radians |
| `Quaternion.Slerp` / `SlerpUnclamped` | `Quat::slerp` (clamped) / `slerp_unclamped` | the short arc, constant angular speed; nearly equal rotations fall back to a normalized lerp |
| `Vector3.ProjectOnPlane`, `SignedAngle`, `ClampMagnitude` | `Vec3::project_on_plane`, `signed_angle`, `clamp_magnitude` | `signed_angle` is in radians |
| `AnimationCurve.Evaluate` | `Curve::evaluate` | cubic Hermite with tangents as slopes (`CurveKey`); an infinite tangent is a step; `Wrap::{Clamp, Loop, PingPong}` before and after; **no weighted keys**; the file format is `*.curve.ron` (`cargo xtask curve`), not Unity's YAML |
| `Gradient.Evaluate` | `Gradient::evaluate` | color and alpha keys apart; `Blend` or `Fixed`; the result is a `Color` of bytes, rounded half up |

**Write these functions from their published definitions and your recorded vectors,
never from Unity's source** (see [Licenses](#licenses)).

### 4.3 The frame loop

`Game::update(input, audio, dt)` runs once a frame with the measured `dt`. Unity runs
`FixedUpdate` at a fixed step (0.02 s by default), then `Update`, then coroutines, then
animation, then `LateUpdate`. If your movement integrates in `FixedUpdate`, every jump
distance in your level design was measured with that step: keep it.

```
frame(dt_real):
    unscaled_dt = min(dt_real, max_step)
    dt = unscaled_dt * time_scale
    apply pending spawns: awake, on_enable, then start
    acc += dt
    while acc >= fixed_dt:
        fixed_update of every behaviour, in execution order; move bodies; triggers
        acc -= fixed_dt
    update, in order
    coroutines
    animation
    late_update, in order
    apply pending disables and destroys
render: read the state, interpolate bodies by acc / fixed_dt, change nothing
```

Pause and hit-stop stay what they were (writes to the time scale), and whatever read
`Time.unscaledDeltaTime` reads `unscaled_dt`. `trino_core::FixedStep` is the accumulator:
`FixedStep::new(50)` is Unity's 0.02 s, `advance(dt)` returns the steps to run (capped, so a
long frame cannot start a spiral) and `Steps::alpha`, the fraction of a step for the
interpolated draw. Its time is whole microseconds, so the same `dt` series gives the same
counts on every target and in a recording. Unity's `Time.maximumDeltaTime` is
`RunConfig::max_dt` and `WebConfig::max_dt` (0.1 s by default). `Time.timeScale = 0` is a `dt` of 0. The
recipe is in [COOKBOOK.md](../COOKBOOK.md#run-a-simulation-at-a-fixed-step); the random
numbers that decide what the game does belong in the state (`trino_core::Rng`, hashed with
`Rng::hash_into`), and the cosmetic ones in another generator outside it.

### 4.4 MonoBehaviours

Trino has no components with behaviour, and will not grow them
([ENTITIES.md](../ENTITIES.md) explains why). You choose per system:

- **A compatibility layer in your game** when you want the code to keep its shape: a
  `World` of objects with a generational id, one `Vec<T>` per behaviour type, active
  flags, a transform hierarchy, creation and destruction applied at fixed points of the
  frame, and an execution order generated from your `[DefaultExecutionOrder]`
  attributes. `EntityStore` stays what draws and collides, linked by `Entity::user`.
  This costs a few thousand lines once and makes the rest a translation.
- **Idiomatic state** when a system is small or you want it on a console later: one
  struct, arrays, an explicit update. [COOKBOOK.md](../COOKBOOK.md) has the patterns.

| Unity | In the port |
|---|---|
| `Awake`, `OnEnable`, `Start`, `OnDisable`, `OnDestroy` | Methods your layer calls at the same points |
| `GetComponent<T>()`, `FindObjectsOfType<T>()` | A lookup in the per-type tables |
| `Instantiate`, `Destroy` | Queued, applied at the frame's fixed points |
| `transform.position`, `localPosition`, `Rotate` | Your layer's transform, same meaning |
| `UnityEvent`, C# events | A typed event queue drained at one point of the frame |
| `DontDestroyOnLoad`, singletons, statics | Fields of a `Services` struct that outlives a scene change |
| `[RuntimeInitializeOnLoadMethod]`, `sceneLoaded` | Explicit calls, in a fixed order, when you change scene |
| `SceneManager.LoadScene` | Drop the world, ask for the level's asset group, rebuild from the scene |

### 4.5 Coroutines

There are two ways, and a large project should try both on two real coroutines before
choosing:

| | Phased sequences | `async fn` on a tiny executor in the game |
|---|---|---|
| Shape | A table of steps `(duration, action)` and a cursor in your state | Almost the C# line for line; `yield return null` becomes `next_frame().await` |
| Snapshots, replays, state hash | Yes: the cursor is plain data | No: the future is opaque |
| Hot reload | Keeps running | Restarts the scene |
| Cost | Rewriting each routine | Writing the executor once |

A fight or a cutscene that must replay from a recording wants the first. A long scripted
death scene that nothing else depends on may take the second. The cookbook has the first
as code: [a timer and a table of beats](../COOKBOOK.md#timers-and-sequences-as-data-what-a-coroutine-becomes),
and [a checkpoint as a copy of the plain state](../COOKBOOK.md#a-checkpoint-is-a-copy-of-plain-state),
which is what a respawn becomes when the cursor is data.

### 4.6 ScriptableObjects

Each ScriptableObject class becomes a type of a tuning table and each `.asset` a table of
it ([`[tuning.*]`](../ASSETS.md#tuning-tables)): the engine writes the Rust constants,
checks every field by line, prints a `diff` for the pull request, and the PC changes the
values while the game runs, as the Inspector did in Play mode (and here they stay).

The conversion from `.asset` to RON is yours. Derive field names one to one
(`_fallSpeed` becomes `fall_speed`) and make the converter fail on a field with no
destination. Carry the asset's version into the table's `version`; refuse an old one
instead of porting its upgrade code. The proof is a field-by-field diff against the YAML.

### 4.7 Physics and the player

Trino has no rigid-body solver. What it has is deterministic: a static world, rays,
shape casts (sphere, capsule, box), overlaps, triggers and a character controller.

- A **`CharacterController`-based player** ports to the engine's controller if its feel
  can change a little: the body is a box and the rules are the engine's.
- A **Rigidbody player whose velocity your code writes** should keep your code. Build a
  kinematic mover in the game: sweep a capsule with `shape_cast`, slide, probe the
  ground the way your motor did, add the velocity of the platform underfoot. Then your
  motor's math ports unchanged and the trajectories of step 1 decide when it is right.
  Getting out of a solid that moved into the body needs a penetration query that is
  [#181](https://github.com/vitorjordao/Trino/issues/181).
- **Kinematic bodies moved by script** (platforms, doors, most enemies) are positions
  your code already computes.
- **Truly dynamic bodies** are usually few. A rolling boulder is a sphere on a path with
  gravity and a calibrated bounce; a falling platform is a timer and an acceleration.
- `OnTriggerEnter` and `OnCollisionEnter` become events your mover and `TriggerTracker`
  publish.

### 4.8 Input

Declare your actions with the engine's action map, keep the bindings, and use the pad
family for button glyphs in text. Vibration patterns are a small sequencer over the
platform's rumble.

<a id="touch-controls"></a>`Input.touches` is `input.touches()`: `fingerId` is `id` (never
reused), `position` is in game pixels with Y down, and `TouchPhase` has the same five
names (`Canceled` is spelled `Cancelled`). `Input.simulateMouseWithTouches` is always on;
`input.pointer_source()` says when the pointer is a finger's. `Input.touchSupported` is
`platform.has_touch_screen()`, `Application.isMobilePlatform` is `platform.is_mobile()`
and `Application.isFocused` is `platform.focused()`. A click read on release (`IPointerUpHandler`)
also asks `input.pointer_cancelled()`: a cancelled finger lets go without clicking. See
[Several fingers](../COOKBOOK.md#several-fingers).

The other `Application` calls a shipped game makes are one line each:

| Unity | Trino |
|---|---|
| `Application.OpenURL(url)` | `platform.open_url(url)`, an `http` or `https` address, called in the update that sees the press (a browser opens a tab only for a click, key or tap: `Err(NeedsGesture)` otherwise). `platform.can_open_url()` says whether to show the link; the consoles answer `Unsupported`. |
| `OnApplicationQuit`, `OnApplicationPause(true)` to save | `Game::closing(platform)`: call `save_write` in it. The PC's window closing (three seconds at most) and, best effort, a page hidden or left, which may come back. Never on the consoles. |
| `Application.Quit()` | `platform.request_quit()`: the PC ends after the frame, everywhere else it does nothing. Show a Quit entry only when `platform.can_quit()`. |
| `Screen.dpi`, the touch target's size | `platform.display_density()` (physical pixels per logical pixel, 1 on the consoles) and `trino_core::density::picture_px(logical, density, pixel_scale)`; `density::dpi(density)` if the code thinks in dots per inch. |

## 5. Port the tests

| Unity | Trino |
|---|---|
| EditMode `[Test]`, `[TestCase]` | `#[test]` beside the rule it checks |
| PlayMode `[UnityTest]` | The headless test mode: `trino_runner_pc::headless::Headless` steps your game with no window, a manual clock and offline audio |
| `Time.captureDeltaTime`, time scale tricks | A fixed `dt` per step |
| A bot that calls the player's motor | A function that reads the game's state and returns input, stepped by `Headless` |
| `-batchmode -runTests` | `cargo test`, or `cargo trino headless run` |
| A screenshot or video recorder | The headless recorder (PNG frames, GIF, WAV) |
| A recorded session | A `TREC` input recording, checked by state hash (`cargo trino replay check`) |

Notes from the study:

- A PlayMode suite that took hours runs in minutes: nothing waits for a wall clock.
- Drive the bot through **input**, not through the motor's internals, and you also test
  the path from a button to an action, which the Unity bots skipped.
- Hash only what decides the simulation (bodies, timers, the random generator), field by
  field, and keep one green recording per level and per fight as a regression test.
- Generate a list of every Unity test with its state (ported, in progress, not
  applicable and why), and let CI hold it.
- Comparing a frame with a committed image from a game's own test needs helpers that
  live in the engine's tools today ([#202](https://github.com/vitorjordao/Trino/issues/202)).

## 6. Prove parity

Build the comparison once, in the new repository, and let `cargo test` run it against
the references of step 1.

1. **Tables:** tuning and text, by diff.
2. **Positions:** the audit of step 3.1.
3. **Trajectories:** replay the scripted input headless and compare per step. Plot the
   error over time: a constant offset is a setup bug, a growing one is integration, a
   jump is a contact.
4. **Timelines:** the bots finish under the same limits (total time, longest quiet gap).
5. **Images**, in levels, so a failure names its cause:

| Level | What is compared | It isolates |
|---|---|---|
| A | One material on a sphere and a plane | The material conversion |
| B | One camera post, flat materials | Geometry and placement |
| C | The same post with materials, light and post-processing | The light model |
| D | A whole level, by eye, side by side | Everything |

When a level fails, ask the surface before the light. `cargo trino scene shot <scene> --view normals
--probe 320,180 --json` (also `base`, `gloss`, `metal`, `masks`, `depth`, `lod`: Unity's Rendering
Debugger has most of them) says what Trino has at a pixel, and the editor shows the same under the
pointer (View › Surface view). A material's own page draws it on four shapes at real size.

Keep a list of what differs on purpose. When the port is done that list, with the
numbers, is the proof.

## 7. Ship

- **PC:** `cargo trino package pc` builds the Linux, Windows and macOS packages, with
  `--itch` and `--steam` ([SHIPPING.md](../SHIPPING.md)). In `pc/src/main.rs`, use
  `trino_runner_pc::project_root!()` (not `env!("CARGO_MANIFEST_DIR")`) so the shipped
  executable never embeds build-machine paths (`package pc` rejects any binary that does).
- **Web:** `cargo trino build web` writes a folder to serve, WebGPU with a WebGL2
  fallback. A page of your own, a zip for itch.io and a demo that packs only some levels
  are [#201](https://github.com/vitorjordao/Trino/issues/201).
- **Phones in the browser** need multi-touch
  ([#199](https://github.com/vitorjordao/Trino/issues/199)); the display density is
  `Platform::display_density` (step 4.8).
- Measure against the baseline of step 1 before you announce anything.

## What belongs to the engine and what stays in your game

When the port needs something Trino lacks, ask who else would use it.

- **To the engine:** what any game wants and every target can answer, even if the answer
  on a console is "no effect" (a material field, a collider shape, an input source, a
  tool). Open an issue with the tier per platform.
- **In your game:** what only a Unity port wants (the component lifecycle, coroutines,
  `Mathf`'s quirks, .NET's random generator). It is the debt of where the code came
  from, and it can be retired system by system after parity.

## Licenses

- Your content is yours: scenes, models, textures, audio and the C# you wrote.
- Unity's packages are licensed for use with Unity. Do not copy code, shaders, fonts or
  textures from the engine, URP or any package into the port. That includes
  `LegacyRuntime.ttf`, the default materials and textures, and sample assets.
- Unity's C# reference source is published for reading only. Write the functions you
  need from the public documentation and from values you recorded in your own project.
- Check every third-party asset again: a license bought for a Unity project may not
  cover another engine.

## Checklist

- [ ] Targets, tolerances and the stop condition are written down
- [ ] The Unity commit is tagged; baseline, vectors, trajectories, pictures and bot
      timelines are recorded and committed
- [ ] The project builds for the PC and the Web at a pinned engine commit, with CI
- [ ] The math layer passes every recorded vector
- [ ] The pure rules and their tests are ported
- [ ] One scene imports with every entity within 1 mm
- [ ] The vertical slice runs, with a parity report, and the decision to go on is made
- [ ] Each level: content, mechanics, tests, a green recording, pictures at the agreed level
- [ ] Performance is at or above the baseline
- [ ] Packages built from the port; the list of intended differences is published
