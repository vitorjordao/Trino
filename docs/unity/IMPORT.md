# Importing a Unity export

`cargo xtask unity import` turns a Unity export
([EXPORT_FORMAT.md](EXPORT_FORMAT.md), written by the package in
[tools/unity](../../tools/unity/README.md)) into Trino's own files. It runs without Unity,
over the export folder alone.

```
cargo xtask unity import <export-dir> [--project <dir>] [--rules <file.ron>]
                                      [--strict] [--json] [--plant <entity>=<mm>]
```

| Option | What |
|---|---|
| `<export-dir>` | The export. It is validated first (`check-export`'s groups); an invalid export is refused with the reason |
| `--project <dir>` | The Trino project to write into (default: `$TRINO_PROJECT`, else the current folder). It must have a `trino.toml` (the import refuses a folder that is not a project, so a run from the wrong folder writes nothing) |
| `--rules <file.ron>` | What each of your own classes becomes ([the rules file](#the-rules-file)) |
| `--strict` | A class with no rule fails the import (exit code 1) |
| `--json` | The report as JSON on stdout |
| `--plant <entity>=<mm>` | A self-test of the audit: moves one entity (a name path such as `Parent/Child`) by that many millimetres, runs the audit, **writes nothing** |

The exit code is 0 when the report has no error: an audit failure, a manifest clash, more
collision layers than the engine has, `--strict` with unmapped classes. **An import with an error writes nothing.**

## What it writes

```
scenes/<scene>.scene.ron               one per scene of the export
scenes/<scene>.lights.ron              point and spot lights (the engine has none yet)
scenes/<scene>.physics-extra.ron       rigidbodies, capsules along X or Z
prefabs/<prefab>.prefab.ron            one per prefab and per model that is instanced
assets/shared/models/<model>.glb       model masters
assets/shared/sprites/<texture>.png    textures (JPEG and TGA are decoded to PNG)
assets/materials/<material>.material.ron
assets/physics.ron                     collision layers (only if absent, or if it is the importer's own)
assets/manifest.toml                   [models.*], [sprites.*], [scenes.*] in a generated block
assets/unity-import/report.txt         the full report
assets/unity-import/index.txt          the files the importer made (so a re-run can remove stale ones)
```

Files are named from the Unity names, lowercased: `Cube.fbx` becomes `cube`. When two
assets would share a name, **all** of them get `-<6 hex of a hash>` of their identity, so
the result does not depend on the order they are met.

### Transforms

Position and scale are copied (Trino and Unity are both left-handed, Y up, in metres).
The rotation goes from the quaternion to Euler degrees with `R = Rz·Ry·Rx`
([MIGRATING.md §3.1](MIGRATING.md#31-coordinates)). When the Y angle is 90 degrees X and Z
turn about the same axis: Z is written as 0 and X carries the turn, and the report names
the entity. A negative scale (it mirrors) and a non-uniform scale under a rotated parent
(it shears) are reported by name: the PC and the Web draw both right, the N64 and the 3DS
don't ([ADR 0081](../adr/0081-any-scale-and-mirror.md)), so bake those meshes for a console.

### The audit

After a scene is written in memory, the engine's own `resolve` places every entity and the
importer compares each world position with the export's `world` matrix. The limit is
**1 mm**; one entity over it fails the import and names the entity, the Unity path and the
distance. The report prints the worst case per scene.

The engine's `sin` and `cos` are a polynomial, up to about 1e-3 off, so a part far from a
turned parent lands centimetres away from where Unity has it. The importer corrects what
it can: a plain entity gets the local position that, through the engine's own parent
matrix, lands on Unity's spot (the report counts these as `compensated`). A prefab
instance's parts cannot be corrected one by one, so an instance that fails the audit is
unpacked into plain entities and audited again. `--plant` shows the audit catching an
error: `--plant NonUniformParent/NonUniformChild=5` fails and names that entity.

### Prefabs

A prefab or model document becomes `prefabs/<name>.prefab.ron`, with an identity root. A
scene's instance stays an instance (`prefab: Some((path, overrides))`) when everything it
changes fits what an instance can override:

- the root's name, position, rotation, scale and active flag (the instance entity carries
  them);
- one material on a part that draws one model (`Override.material`);
- a child's active flag (`Override.visible`);
- a simple field (int, float, bool, text) of a class whose props the prefab already has
  (`Override.props`);
- overrides of parts the prefab no longer has (they are dropped and reported);
- overrides of an Animator (dropped and reported: animators are not imported yet);
- objects added directly under the instance root (they stay children of the instance).

Anything else **unpacks** the instance into plain entities, and the report says which
override did it: a child's transform, a changed collider, an added or removed component, a
removed object, another property, a material on a part that draws several, a missing
prefab asset. Nested instances inside a prefab are flattened.

### Models

A mesh becomes a `.glb` master in **engine coordinates**: the data is written as Unity has
it, with no mirror and no index flip (Unity's world is the engine's), so there is no
round trip through a format that mirrors. Only the texture's `v` is flipped, because glTF's
origin is the top. At most 65,535 vertices per model; quads become two triangles.

A mesh drawn with several materials is **split per submesh**: the entity gets one child
(`sub-0`, `sub-1`...) and one model per submesh, and the report says so. A tiling or
offset on a material is baked into the model's UVs (the model's name then carries a hash of
it). A material's base texture is the model's `texture`.

### Colliders

| Unity | Trino |
|---|---|
| Box, aligned or turned about Y only | `Box(size)`; a turn about Y is an exact Yaw box |
| Box tilted off the vertical | A 12-triangle mesh collider (`box-<hash>`, `collision = "visual"`, PC only), reported. The engine's tilted boxes collide as their bounding box |
| Sphere | `Sphere(radius)` |
| Capsule along Y | `Capsule(radius, height)` |
| Capsule along X or Z | No collider; listed in `<scene>.physics-extra.ron` |
| Mesh collider, convex | `Mesh("models/<name>-hull")`, `collision = "auto-hull"` |
| Mesh collider | `Mesh("models/<name>-col")`, `collision = "visual"` |
| A mesh trigger | The mesh's bounding box, reported |
| Character controller | `character: Some((height, radius, max_slope_deg, step_height))` |
| A second collider on one object | A child entity `collider-2`... |
| Rigidbody | `<scene>.physics-extra.ron` and the report |

An inactive object keeps no collider. Layers: the importer writes `assets/physics.ron`
with `world` and the Unity layers that colliders use (at most 16), with `ignore` pairs
from Unity's collision matrix. A `physics.ron` you wrote is left alone.

### Materials

URP Lit, Simple Lit and Unlit map to `material.ron`: base color (`tint`), base map, `shading`
(Unlit for Unlit), emission (`emissive` and `emissive_strength`: a linear project's HDR color
is linear light, so it is encoded first), metallic (`metal`), double sidedness, smoothness
(`gloss`), blend (opaque, alpha, additive, multiply), filter and a base map clamped on both
axes (`wrap: Clamp`). What a material file can't hold (an alpha clip's cutoff, multiply) is
reported; both exist in code ([MIGRATING.md §3.5](MIGRATING.md#35-materials-and-shaders)).

The **normal, metallic and occlusion maps** become the material's `maps`
([ADR 0121](../adr/0121-surface-maps.md); PC and Web, a console draws the base map):

- The normal map goes over as it is, with `kind = "normal"` in the manifest and its strength as
  `normal_scale`. Unity's masters have green up, as the engine's. A map that Unity makes from a
  gray height is left out: `cargo xtask texture normal-from-height` makes one.
- Metalness (red of the metallic map), smoothness (its alpha) and occlusion (green of the other,
  at its strength) become one picture, `sprites/<the two names>-orm`, `kind = "orm"`. The
  smoothness slider multiplies the map's, as in URP. Smoothness kept in the base map's alpha is
  reported and the slider alone is used.
- A map whose sides are no powers of two is left out, and the report says so: a data map always
  has its mipmaps.
- A material with maps and no base map gets a white one: a model keeps its texture coordinates
  only for a texture.

**Another shader** gets a placeholder material and a report line listing the shader's
properties, so you know what to rebuild by hand
([MIGRATING.md §3.5](MIGRATING.md#35-materials-and-shaders)).

### LOD groups

A `lod_group` becomes `model.lod` on the entity of level 0: each level's model and a
distance computed from the group's size and the level's screen-relative height, assuming a
60 degree vertical field of view (the report says so).

### Environment

The sun (`render_settings.sun`, else the first directional light) becomes
`environment.light` (`dir` is the light's forward axis). The main camera gives
`environment.camera`. Linear fog gives `environment.fog`; ambient gives `ambient_color`
and, for a tri-light, `ground_color`. Point and spot lights go to `<scene>.lights.ron`.
Skyboxes, volumes (post-processing), particles and uGUI are named in the report.

### Names

Entity names are kept. A `/` in a name becomes `_` (a name path is joined with `/`), and a
name repeated among siblings gets `-2`, `-3`... Both are reported, so a name path is unique
in a scene.

### Re-running

Every output is built in memory first, then compared with the disk: only files whose bytes
differ are written, and files the last run made and this one does not (listed in
`assets/unity-import/index.txt`) are removed. Two runs over the same export write
identical bytes (no dates, no machine paths), and a second run reports `0 file(s)
written`. The importer's manifest entries sit between two marker lines at the end of
`assets/manifest.toml`; the rest of the file is yours and is never changed. If you declare
the same `[models.*]` or `[sprites.*]` name yourself, the import fails and says which.

## The rules file

A RON file maps your own MonoBehaviour classes (by full name, namespace included):

```ron
(
    version: 1,
    // Unity tag -> Trino tag. Unlisted tags become their lower case.
    tags: { "Ground": "ground" },
    // Unity layer name -> the collider layer of assets/physics.ron (default: the name in
    // lower case, spaces as dashes).
    layers: { "Ground": "ground" },
    scripts: {
        // The serialized fields become the entity's `props` (ADR 0053); `fields` keeps only
        // the ones listed.
        "Game.Level.Door":      Props(kind: "door", fields: ["opensAt", "target"]),
        // A tag on the entity.
        "Game.Level.Spikes":    Tag("hazard"),
        // A solid (or a trigger) the size of the model, when the object has no collider.
        "Game.Level.KillZone":  Collider(trigger: true),
        // Means nothing in Trino.
        "Game.Cameras.Follow":  Ignore,
        // A trailing `.*` covers a namespace; the longest match wins.
        "Game.Debug.*":         Ignore,
    },
)
```

A class with **no rule** is listed in the report (`unmapped_classes`, with each entity) and
`--strict` turns the list into a failure. Classes of Unity's own packages (`UnityEngine.`,
`UnityEditor.`, `Unity.`, `TMPro.`, `Cinemachine.`) need no rule; the report counts them.

`Props` fields convert like this: int, bool, text and float as they are (an enum is its
integer, a layer mask its bits), `Vector2/3`, `Color` (bytes), a quaternion as Euler
degrees, an `AnimationCurve` as its `(time, value)` keys, arrays as lists, and a reference
to another object in the scene as the **name path** of that entity (inside a prefab, a
relative `./child`). A reference to an asset, a managed reference and nested structs have
no type in `props`; the field is left out and the report says which. An object with several
such classes gets a block for each (`blocks`, ADR 0097), in the order of its components, and a
component switched off is a block with `enabled: false`.

## The report

`assets/unity-import/report.txt` (and the same on stdout, shortened to five findings per
category; `--json` for tools) has:

- **made:** counts of scenes, prefabs, models, materials and textures, prefab instances
  kept, instances unpacked;
- **findings**, errors first, then warnings, then info, grouped by category: `audit`,
  `unpacked`, `unknown_shader`, `unmapped_script`, `negative_scale`, `gimbal`,
  `split_by_submesh`, `tilted_box`, `capsule_axis`, `compensated`, `skinned_mesh`, ...
- **audit:** per scene, the entities compared and the worst distance in millimetres, with
  the entity;
- **budget per scene:** entities, draws, triangles and collision triangles (the numbers
  that matter on a Nintendo 64 and a 3DS), and a **merge proposal**: the static meshes
  (batching-static objects) grouped by material and 16 m cell, with how many draws a merge
  would save. The importer proposes; it does not merge.
- On stdout, the last line: files written, unchanged and removed.

## Not yet

These parts of the export are read but not written; each has a report line where it
matters.

- Skinned meshes, skeletons, clips and controllers (`assets/anim/*.anim.ron`), the Animator.
- Audio sources and sound files, sprite sheets.
- Nested prefab instances inside a prefab are flattened.
- Volume profiles to `environment.post`, EXR textures, ScriptableObjects.
