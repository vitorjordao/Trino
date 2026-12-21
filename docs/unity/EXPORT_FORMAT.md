# The Unity export format

The neutral format between the two halves of the Unity import path:

- the **exporter**, a Unity Editor package run in batch mode
  ([#172](https://github.com/vitorjordao/Trino/issues/172)), writes it:
  `tools/unity/exporter/`, with its command in
  [tools/unity/README.md](../../tools/unity/README.md);
- the **importer**, `cargo xtask unity import`
  ([#173](https://github.com/vitorjordao/Trino/issues/173)), reads it and writes Trino's
  own files.

[MIGRATING.md](MIGRATING.md) says where this sits in a port. This page is the contract:
an exporter and an importer written from it, by people who never talk, must agree.

Format name `trino-unity-export`, **version 1**.

`cargo xtask unity check-export <dir>` validates an export against this page (§12.2).
`tools/unity/fixture-export/` is a real one, written by the exporter from the fixture
project (§12.1). The reader and every check are the `trino-unity` crate (`crates/unity`),
which the importer shares.

## 1. Principles

1. **The export holds what Unity has in memory, unconverted.** Unity's frame (left-handed,
   +Y up, +Z forward, metres), local rotations as quaternions `(x, y, z, w)`, angles in
   degrees, UVs with `v = 0` at the bottom, triangles wound clockwise when seen from the
   front, colors as the API returns them. Euler angles are never exported. Every
   conversion belongs to the importer.
2. **Resolved content.** Prefab instances are expanded with their overrides applied,
   meshes are the imported ones (the FBX importer's scale and axes already in them),
   clips are sampled per transform. Nothing needs Unity's YAML to be read again.
3. **Deterministic.** The same project state gives the same bytes: sorted keys, stable
   ids, no dates, no machine paths, no instance ids. A small change in Unity is a small
   diff.
4. **Text for what is reviewed, binary for bulk.** Hierarchies, components, fields,
   materials and settings are JSON. Vertices, indices, weights and sampled clips are
   content-addressed binary files. Images and audio keep their original files.
5. **Lossless before useful.** What the engine has no meaning for is still exported, as a
   generic field dump (§6.3). The importer ignores what it does not know.

### 1.1 Compatibility

| Change | Rule |
|---|---|
| A new optional field, a new section, a new binary stream tag, a new `kind` value | `format_revision` goes up. Readers ignore unknown fields, sections and tags; an unknown `kind` is skipped and reported |
| A field removed or renamed, a meaning or unit changed, a binary layout changed | `format_version` goes up. A reader refuses a version above the one it knows |

Any JSON object may carry an `ext` member: an object whose keys are
`"<namespace>.<name>"`. The exporter uses `unity.` for raw data outside this page; a
project's own Editor hooks use their own namespace. Readers ignore `ext` they do not
know.

## 2. Layout

```
export/
  manifest.json                      what is in the export (§4.1)
  project.json                       project-wide settings (§4.2)
  scenes/<slug>.<guid>.json          one per scene
  prefabs/<slug>.<guid>.json         one per .prefab
  models/<slug>.<guid>.json          one per imported model (FBX): hierarchy, meshes, avatar, clips
  meshes/<slug>.<guid>.json          assets that hold meshes and are not models (*_Meshes.asset, Unity's built-ins)
  materials/<slug>.<guid>.json       one per .mat
  textures/<slug>.<guid>.json        import settings, sprites
  textures/<slug>.<guid>.<ext>       the image (§9)
  clips/<slug>.<guid>.json           one per .anim
  controllers/<slug>.<guid>.json     one per .controller
  audio/<slug>.<guid>.json           import settings
  audio/<slug>.<guid>.<ext>          the original file, copied byte for byte
  data/<slug>.<guid>.json            ScriptableObject assets and every other native asset (§9.4)
  bin/<hash>.tuxb                    binary data (§3)
```

One JSON **document** per source asset file, whatever sub-assets it holds: a model's
document has its meshes, embedded materials, avatar and clips; a `*_Meshes.asset`
document has its meshes and the materials stored beside them (the studied game keeps 34
materials inside its mesh containers).

**The directory** is chosen by the first rule that matches: the asset is a scene →
`scenes`; its importer is `ModelImporter` → `models`; it is a prefab → `prefabs`; it
holds at least one `Mesh` → `meshes`; its main object is a `Material` → `materials`, a
`Texture` → `textures`, an `AnimationClip` → `clips`, an `AnimatorController` →
`controllers`, an `AudioClip` → `audio`; anything else → `data` (an
`AnimatorOverrideController`, a physics material, an avatar mask). Unity's two built-in
containers have no main object: the same rules run over what they hold (`meshes`, then
`materials`, then `textures`), and their documents list only the sub-assets the export
references.

**File names.** `<guid>` is the asset's GUID, 32 lowercase hex digits. `<slug>` is for
people only: the asset's file name without its last extension, each UTF-16 code unit
outside `[A-Za-z0-9_-]` replaced by `_`, cut to 64 units, `_` if empty
(`Foço circular plataforma.fbx` → `Fo_o_circular_plataforma`). Names are therefore
ASCII, case-collision free and legal on Windows. Readers find a document through
`manifest.json`, never by building a name.

**What an export contains.** The scenes chosen (by default every enabled scene of the
build settings); every prefab, model and ScriptableObject under the configured roots
(default `Assets/`); and the closure of what those reference:

- a referenced asset **under the roots** gets a document;
- one **outside the roots** (a package, Unity's built-in resources) gets a document only
  when it is a `Mesh`, a `Material`, a `Texture` or a `Sprite` **and** the reference
  comes from a scene, a prefab, a model, a material, a clip or a controller. From a
  `data/` document's dump and from `project.json`, references are followed only to
  assets under the roots: a URP pipeline asset names dozens of the pipeline's internal
  shaders, textures and materials, which are no part of the game;
- everything else that is referenced is listed as **external** (§4.1): scripts, shaders,
  compute shaders, fonts, text assets, audio mixers, render textures, lighting data,
  other scenes, and what the two rules above left out.

The roots, the scene choice and the extra clip pairs of §8.2 are the exporter's
configuration, documented with its command; the manifest records the roots.

## 3. Text and binary encodings

### 3.1 JSON

JSON, not RON: the exporter is C# with no dependencies, and a canonical JSON writer is a
hundred lines, while RON has no C# writer; the importer already has `serde_json` (a
dependency of `xtask`).

Canonical form, so that equal data gives equal bytes:

- UTF-8, no BOM, `\n` line ends, one `\n` at the end of the file.
- Two spaces of indent per level. An object is written one member per line. An array
  with no object or array among its elements is written on one line (`[0, 1.5, -0]`);
  any other array one element per line. Empty: `{}` and `[]`.
- **Keys are sorted** by code unit, ascending. Every key in the format is
  `[a-z0-9_.]+`, so UTF-16 and UTF-8 order agree. Names that come from the project
  (fields, parameters, states) are always *values*, in arrays that keep Unity's order.
- Strings escape `"`, `\`, `\n`, `\r`, `\t`, and other characters below U+0020 as
  `\u00xx` (lowercase hex). Everything else is literal.
- The examples on this page are compacted to save space. A real file follows the two
  rules above.
- A field marked **O** (optional) in the tables is omitted when it equals its default.
  A field marked **R** is always written. `null` appears only where a type says
  "or `null`".

Numbers:

| Type | Written as |
|---|---|
| `f32` | A decimal that parses back to the same bits, with at most 9 significant digits: C# `v.ToString("R", CultureInfo.InvariantCulture)`. Exponents (`1E-05`) and `-0` are kept as produced. The text has one of three shapes: an integer (`190`), a decimal without a trailing zero (`15.707963`), or one digit, an optional fraction, `E`, a sign and at least two digits (`4.235251E-08`). Never `1.0`, `0.50` or `1e5` |
| `f64` | The same with `double` (at most 17 digits) |
| Non-finite | The strings `"NaN"`, `"Infinity"`, `"-Infinity"` (a constant curve tangent is an infinity) |
| `i32`, `u32`, `i64` | Plain integers. A reader must keep 64 bits |
| A number of a field dump (§6.3) | Its `kind` and `type` say which of the above it is |
| ids, file ids, hashes | Always strings |

Types used in the tables:

| Name | JSON |
|---|---|
| `vec2`, `vec3`, `vec4` | `[f32; n]` |
| `quat` | `[x, y, z, w]` |
| `color` | `[r, g, b, a]`, `f32`, unclamped (HDR values pass 1) |
| `mat34` | 12 `f32`, row-major: `m00 m01 m02 m03  m10 … m23`. Translation is elements 3, 7 and 11; the fourth row is `0 0 0 1` |
| `bounds` | `{"center": vec3, "extents": vec3}` (half sizes) |
| `guid` | 32 lowercase hex digits |
| `fid` | A local file id: a signed 64-bit integer as a decimal string |
| `id` | An object's id inside its document (§5.1) |
| `ref` | A reference (§5.2), or `null` |

### 3.2 The binary container (`.tuxb`)

One file per mesh and per sampled clip. Little-endian. Every offset and the file length
are multiples of 8; padding bytes are zero.

Header, 32 bytes:

| Offset | Size | Field |
|---|---|---|
| 0 | 4 | Magic `54 55 58 42` (`"TUXB"`) |
| 4 | 2 | `u16` container version = 1 |
| 6 | 2 | `u16` kind: 1 mesh, 2 clip samples (3 is reserved for light probes) |
| 8 | 4 | `u32` stream count `N` |
| 12 | 4 | `u32` offset of the first stream's data = `32 + 32·N` |
| 16 | 8 | `u64` file length |
| 24 | 8 | Zero |

Then `N` stream entries of 32 bytes:

| Offset | Size | Field |
|---|---|---|
| 0 | 4 | Tag, 4 ASCII bytes, padded with spaces |
| 4 | 1 | `u8` element type: 1 `u8`, 2 `u16`, 3 `u32`, 4 `i32`, 5 `f32` |
| 5 | 1 | `u8` components per element (1 to 16) |
| 6 | 2 | `u16` index (the blend-shape frame; 0 elsewhere) |
| 8 | 4 | `u32` element count |
| 12 | 4 | Zero |
| 16 | 8 | `u64` data offset from the start of the file |
| 24 | 8 | `u64` data length = count × components × size of the type |

Data follows in table order, each stream starting at the next multiple of 8. A stream
with no elements is not written. The order of the streams is fixed per kind (§7.1,
§8.2), so equal content is equal bytes. Readers skip tags they do not know.

**Name and deduplication.** `<hash>` is the first 32 hex digits (lowercase) of the
SHA-256 of the whole file. Two meshes with the same geometry are one file. SHA-256
because .NET has it built in; on the Rust side `trino-unity` has its own
(`crates/unity/src/sha256.rs`), so nothing is added to the workspace's dependencies.

## 4. The manifest and project settings

### 4.1 `manifest.json`

| Field | Type | | Meaning |
|---|---|---|---|
| `format` | str | R | `"trino-unity-export"` |
| `format_version`, `format_revision` | u32 | R | `1`, `0` |
| `exporter_version` | str | R | The exporter script's own version |
| `unity_version` | str | R | `Application.unityVersion` (`"6000.3.24f1"`) |
| `product_name` | str | R | `PlayerSettings.productName` |
| `commit` | str or `null` | R | The `HEAD` commit of the repository whose `.git` is in the project folder (a parent folder's is not read); `null` otherwise |
| `roots` | [str] | R | The configured asset roots |
| `scenes` | [obj] | R | The scenes of the build first, in build order, then the others by `path`: `guid`, `path`, `file`, `build_index` (i32: the index among the enabled build scenes, −1 for a scene outside the build), `name` |
| `assets` | [obj] | R | Sorted by `path`: `guid`, `path`, `file` (relative to the export), `kind` (the directory name), `main` (`fid` of the main object; `"0"` for Unity's built-in containers, which have none), `main_type` (C# full name; `"UnityEngine.Object"` for those) |
| `external` | [obj] | R | Referenced but not exported, sorted by `guid` then `file_id` (both as text): `guid`, `file_id`, `path`, `type`, `name`. Scripts are here (`type` `"UnityEditor.MonoScript"`): the `script` of a component or a ScriptableObject (§6.3) names a pair of this list |
| `bins` | [obj] | R | Sorted by `hash`: `hash`, `kind` (`"mesh"`, `"clip"`), `bytes` (u64) |
| `diagnostics` | [obj] | R | Sorted by `where`, then `code`, then `message`: `severity` (`"error"`, `"warning"`, `"info"`), `code`, `where` (a path or `path#id`), `message` |

`path` values are project-relative with `/` (`Assets/Game/Scenes/Level1.unity`).
Unity's built-in resources keep the paths the AssetDatabase gives them
(`Library/unity default resources`, GUID `0000000000000000e000000000000000`;
`Resources/unity_builtin_extra`, GUID `…f000…`).

Diagnostic codes: `missing_script`, `missing_reference`, `unreadable_mesh`,
`unreadable_texture` (§9.2), `unreadable_asset` (an asset file Unity could not load),
`non_affine_matrix`, `unsupported_property`, `curve_path_not_in_rig`,
`clip_not_sampled` (a rig that was gone when its clips were sampled, §8.2),
`missing_scene` (a scene the Build Settings list as enabled whose file is gone: skipped),
`platform_override` (`info`: a texture or an audio clip has import settings of its own for the
active build target, §9.2), `id_collision` (an error).
An export with an `error` is not valid: the exporter exits with a failure and the
validator refuses it.

### 4.2 `project.json`

| Field | Type | | Meaning |
|---|---|---|---|
| `color_space` | str | R | `"linear"` or `"gamma"` |
| `render_pipeline` | obj | R | `name` (the pipeline asset's C# type, `"builtin"` when none), `asset` (`ref`: the pipeline asset, exported under `data/`) |
| `physics` | obj | R | `gravity` (vec3, m/s²), `default_solver_iterations` (i32), `default_contact_offset` (f32, m), `bounce_threshold` (f32), `sleep_threshold` (f32), `queries_hit_triggers` (bool), `auto_sync_transforms` (bool), `simulation_mode` (`"fixed_update"`, `"update"`, `"script"`) |
| `time` | obj | R | `fixed_timestep` (f32, s), `maximum_allowed_timestep` (f32, s), `time_scale` (f32). As `Time` returns them: Unity 6 keeps the fixed step as a count of 1/141,120,000 s, so a project set to 0.02 exports `0.0199999921` |
| `layers` | [str; 32] | R | Layer names by index, `""` for unnamed |
| `collision_matrix` | [u32; 32] | R | Row `i`: bit `j` set when layers `i` and `j` collide |
| `tags` | [str] | R | The project's tags, in order, built-ins included |
| `sorting_layers` | [obj] | R | `name`, `unique_id` (i32), in order |
| `quality` | obj | R | `current` (u32), `levels`: `name`, `render_pipeline` (`ref`), `fields` (§6.3 dump of the level) |

Per-scene settings (ambient, fog, sky, sun) are in the scene's document. URP volumes are
ordinary components and assets: a `Volume` is a script component whose dump references a
`VolumeProfile` under `data/`, with one ScriptableObject per override (Bloom,
Tonemapping…).

## 5. Identity and references

### 5.1 Stable ids

| Where | The id of a GameObject or component |
|---|---|
| Asset documents (prefabs, models) | The local file id: `AssetDatabase.TryGetGUIDAndLocalFileIdentifier`, as a `fid` (`"942223618672288476"`) |
| Scene documents | From `GlobalObjectId` (`GetGlobalObjectIdsSlow`, one call per scene): `"<targetObjectId>-<targetPrefabId>"`, both unsigned 64-bit in decimal (`"1100485743-0"`; inside a prefab instance `"942223618672288476-1580642"`). File ids are signed and these are not: never compare the two as numbers; `prefab.source` (§6.2) is the link from an instance's object to the asset's |
| Sub-assets (meshes, materials, clips, avatars, sprites, ScriptableObjects, native objects) | The local file id, as `file_id` |
| A mesh or a material stored in a scene file (§7.1, `origin: "scene"`) | Unity gives these no public id. They are numbered `"1"`, `"2"`… in the order the scene's objects first reference them (objects depth first, each one's components in order), meshes and materials sharing one counter. Stable while that order is |

These are what Unity writes in its own files, so they survive renaming, reordering and
reparenting, and a reimport of the Library. The exporter loads scenes from disk and
never exports an unsaved object. Two objects of a document with the same id are an
`id_collision` error.

A hierarchy path was rejected as the id: renaming one parent would change the id of
every descendant and every reference to them. The path is still exported, for names:

**`path`** is the object's names from the root joined by `/`. Inside a name, `\`, `/`
and `#` are written `\\`, `\/` and `\#`. When siblings share a name, the second and
later (in sibling order) get `#1`, `#2`…: `Arena/Visual`, `Arena/Visual#1`. A `path` is
unique in its document and is not an identity: it changes when a homonym is inserted
before it.

### 5.2 References

| Target | Form |
|---|---|
| Nothing | `null` |
| A GameObject of the same document, or its Transform | `{"object": id, "type": "UnityEngine.GameObject"}` (`"UnityEngine.Transform"` or `"UnityEngine.RectTransform"` for the transform). A Transform is not a component in this format: the reference names its GameObject and keeps the type |
| A component of the same document | `{"component": id, "object": id, "type": "<C# full name>"}` (`object` is the owner) |
| An asset or sub-asset, a prefab, or an object inside another prefab or model | `{"file_id": fid, "guid": guid, "type": "<C# full name>"}`. For a Transform in another document, `file_id` is its GameObject's and `type` stays the transform's |
| A reference Unity cannot resolve | `{"missing": true}`, with a `missing_reference` diagnostic |

The local forms are used whenever the target is a GameObject or component of the
document being written, in asset documents too. An asset reference resolves through
`manifest.assets` (by `guid`) to a document, then to the entry with that `file_id` in
the section of its type (`objects`, a component, `meshes`, `materials`, `textures`,
`sprites`, `clips`, `avatars`, `controllers`, `audio`, `scriptable_objects`, `native`).
A `guid` that is a scene's resolves through `manifest.scenes` the same way: a mesh or a
material stored in the scene (§5.1), or the scene object a clip was sampled on (§8.2).
If the `guid` is in neither list, the pair is in `manifest.external` (a package's
shader, a script).

The four forms are told apart by their keys alone: exactly `missing`; exactly `object`
and `type`; exactly `component`, `object` and `type`; exactly `file_id`, `guid` and
`type`.

## 6. Scenes, prefabs and components

A document:

| Field | Type | | Meaning |
|---|---|---|---|
| `kind` | str | R | The directory name: `"scenes"`, `"prefabs"`, `"models"`… |
| `guid`, `path` | | R | The source asset |
| `importer` | str | R | The importer's C# class (`"ModelImporter"`, `"PrefabImporter"`, `"NativeFormatImporter"`, `"TextureImporter"`, `"AudioImporter"`; `"DefaultImporter"` for a scene), `"builtin"` for Unity's resources. Unity's API hands native assets and scenes the base `AssetImporter`: for those the name is the importer key of the asset's `.meta` file |
| `main` | fid | R | The main object; `"0"` for Unity's built-in containers. Absent in scenes |
| `objects` | [obj] | O | The GameObjects (§6.1) |
| `meshes`, `materials`, `textures`, `sprites`, `clips`, `avatars`, `controllers`, `audio`, `scriptable_objects`, `native` | [obj] | O | Sub-assets, each sorted by `file_id` as a signed number (§7 to §9). A scene's document has `meshes` and `materials` for what is stored in the scene file |
| `model_import`, `texture_import`, `audio_import` | obj | O | Import settings (§7.3, §9) |
| `render_settings`, `lighting` | obj | O | Scenes only (§6.4) |

A prefab document and a model document have the same shape. A prefab variant needs no
field of its own: its root is an instance of the base prefab (§6.2).

### 6.1 Objects

`objects` is flat, in depth-first order with siblings in sibling order, so a parent
always comes before its children.

| Field | Type | | Meaning |
|---|---|---|---|
| `id` | id | R | §5.1 |
| `name` | str | R | `GameObject.name`, as it is |
| `path` | str | R | §5.1 |
| `parent` | id or `null` | R | `null` for a root |
| `local` | obj | R | `{"t": vec3, "r": quat, "s": vec3}`: `localPosition`, `localRotation`, `localScale` |
| `world` | mat34 | R | `Transform.localToWorldMatrix` |
| `rect` | obj | O | RectTransforms only: `anchor_min`, `anchor_max`, `anchored_position`, `size_delta`, `pivot` (vec2) |
| `active` | bool | O | `activeSelf`. Default `true` |
| `layer` | u32 | O | Default 0 |
| `tag` | str | O | Default `"Untagged"` |
| `static_flags` | u32 | O | `StaticEditorFlags` bits (1 contribute GI, 2 occluder, 4 batching, 16 occludee, 64 reflection probe). Default 0 |
| `prefab` | obj | O | A member of a prefab instance (§6.2) |
| `instance` | obj | O | The root of a prefab instance (§6.2) |
| `components` | [obj] | O | In `GetComponents` order, without the Transform (§6.3) |

`world` is redundant on purpose: the importer audits its own output against it (#173),
and the validator checks it against the chain of `local` values (§12).

### 6.2 Prefab instances

Instances are **expanded and annotated**: every object of an instance is in `objects`
with its final values, so an importer can ignore the annotations and get a correct flat
scene; with them it can rebuild the instance. Only the outermost instance is annotated
in a document; what is nested inside a prefab is described in that prefab's document.

On every object that belongs to an instance (the root included):

| `prefab` field | Type | | Meaning |
|---|---|---|---|
| `root` | id | R | The outermost instance root (`PrefabUtility.GetOutermostPrefabInstanceRoot`) |
| `source` | fid | R | The corresponding object in that instance's asset (`GetCorrespondingObjectFromSource`) |

Each component of such an object carries `source` (fid) the same way. A component added
to the instance has no `source`; an object added to it has no `prefab` naming this
instance (an added object that is itself a prefab instance is the root of its own).

On the instance root:

| `instance` field | Type | | Meaning |
|---|---|---|---|
| `asset` | ref | R | The source asset's root GameObject |
| `asset_kind` | str | R | What the asset is (`PrefabUtility.GetPrefabAssetType`): `"prefab"`, `"variant"` (a prefab whose own root is an instance, of a prefab or of a model), `"model"` (an imported file) or `"missing"`. So an instance of a "model prefab" is a `"variant"` in the scene, and that prefab's own root is an instance with `"model"` |
| `modifications` | [obj] | R | `PrefabUtility.GetPropertyModifications`, in Unity's order: `target` (ref to the object in the asset), `target_path` (the `path` of the target's GameObject in the asset's document without its first segment, so with the same escapes and `#n` suffixes; `""` for the root), `property` (the property path, `"m_LocalPosition.x"`), `value` (str, as Unity stores it), `object` (ref) |
| `added_objects` | [id] | R | GameObjects added under the instance |
| `added_components` | [id] | R | Components added to its objects |
| `removed_components` | [obj] | R | `target` (ref into the asset), `target_path` |
| `removed_objects` | [obj] | R | The same |

Every modification is listed, Unity's default ones included (the root's name, position
and rotation): the importer decides which fit what a Trino instance can override.
`target_path` is the address Trino's overrides use (`"trunk/leaves"`).

### 6.3 Components

| Field | Type | | Meaning |
|---|---|---|---|
| `id` | id or `null` | R | §5.1; `null` only for `missing_script` |
| `kind` | str | R | See below |
| `type` | str | R | C# full name (`"UnityEngine.BoxCollider"`, `"Game.Level.CurvedTrack"`) |
| `enabled` | bool | O | For types that have it. Default `true` |
| `source` | fid | O | §6.2 |
| `script` | obj | O | `kind: "script"`: `guid`, `file_id`, `class` (full name), `assembly`, `path` |
| `props` | obj | O | The typed values of the kind (tables below) |
| `fields` | [field] | O | The generic dump (below) |

`kind` is one of `mesh_filter`, `mesh_renderer`, `skinned_mesh_renderer`, `box_collider`,
`sphere_collider`, `capsule_collider`, `mesh_collider`, `rigidbody`,
`character_controller`, `light`, `camera`, `lod_group`, `animator`, `audio_source`,
`script` (any MonoBehaviour, the project's or a package's), `other` (every other built-in
component: `ParticleSystem`, `ParticleSystemRenderer`, `TrailRenderer`, `LineRenderer`,
`ReflectionProbe`, `Canvas`…) and `missing_script`.

`props` is written for the typed kinds. `fields` is written for **every** component
except mesh filters, the two renderers and the four colliders, whose `props` are
complete and whose count is high. So a particle system is a dump of its modules, uGUI is
a dump of its scripts, and a light has both.

**Renderers.** `mesh_filter`: `mesh` (ref, `sharedMesh`).

| `mesh_renderer` field | Type | Meaning |
|---|---|---|
| `materials` | [ref] | `sharedMaterials`; index `i` draws submesh `i` |
| `cast_shadows` | str | `"off"`, `"on"`, `"two_sided"`, `"shadows_only"` |
| `receive_shadows` | bool | |
| `bounds_world`, `bounds_local` | bounds | `Renderer.bounds`, `localBounds` |
| `sorting_layer_id`, `sorting_order` | i32 | |
| `rendering_layer_mask` | u32 | |
| `light_probes`, `reflection_probes` | str | Unity's enum names, lower snake case |
| `lightmap_index` | i32 | −1 when none (§6.4) |
| `lightmap_scale_offset` | vec4 | |

`skinned_mesh_renderer` adds `mesh` (ref), `bones` ([ref], index = bind pose index),
`root_bone` (ref), `quality` (u32: 0 automatic, 1, 2, 4), `update_when_offscreen`
(bool), `blend_shape_weights` ([f32], 0 to 100).

**Colliders.** All have `is_trigger` (bool), `material` (ref, the physics material),
`include_layers`, `exclude_layers` (u32) and `layer_override_priority` (i32). Sizes are
local, before the object's scale; a rotated collider is rotated by its object's `world`.

| Kind | Fields |
|---|---|
| `box_collider` | `center` (vec3), `size` (vec3, full size) |
| `sphere_collider` | `center`, `radius` (f32) |
| `capsule_collider` | `center`, `radius`, `height` (f32, caps included), `direction` (u32: 0 X, 1 Y, 2 Z) |
| `mesh_collider` | `mesh` (ref), `convex` (bool), `cooking_options` (u32) |

**Bodies.**

| Kind | Fields |
|---|---|
| `rigidbody` | `mass` (f32, kg), `linear_damping`, `angular_damping` (f32), `use_gravity`, `is_kinematic` (bool), `interpolation` (`"none"`, `"interpolate"`, `"extrapolate"`), `collision_detection` (`"discrete"`, `"continuous"`, `"continuous_dynamic"`, `"continuous_speculative"`), `constraints` (u32, `RigidbodyConstraints` bits), `automatic_center_of_mass` (bool), `center_of_mass` (vec3) |
| `character_controller` | `center` (vec3), `radius`, `height`, `slope_limit` (degrees), `step_offset`, `skin_width`, `min_move_distance` (f32) |

**Light, camera, LOD, animation, audio.**

| Kind | Fields |
|---|---|
| `light` | `type` (the list below), `color` (color), `intensity` (f32), `bounce_intensity` (f32), `range` (f32, m), `spot_angle`, `inner_spot_angle` (f32, full cone, degrees), `shadows` (`"none"`, `"hard"`, `"soft"`), `shadow_strength`, `shadow_bias`, `shadow_normal_bias`, `shadow_near_plane` (f32), `culling_mask` (u32), `mode` (`"realtime"`, `"mixed"`, `"baked"`), `use_color_temperature` (bool), `color_temperature` (f32, K), `cookie` (ref), `area_size` (vec2). The light points along the object's +Z |
| `camera` | `orthographic` (bool), `orthographic_size` (f32), `field_of_view` (f32, vertical degrees), `near`, `far` (f32, m), `clear_flags` (str), `background` (color), `culling_mask` (u32), `depth` (f32), `rect` (vec4: x, y, w, h), `target_texture` (ref), `allow_hdr` (bool) |
| `lod_group` | `fade_mode` (str), `animate_cross_fading` (bool), `size` (f32), `local_reference_point` (vec3), `lods`: `screen_relative_height`, `fade_transition_width` (f32), `renderers` ([ref]) |
| `animator` | `controller` (ref), `avatar` (ref), `apply_root_motion` (bool), `update_mode`, `culling_mode` (str) |
| `audio_source` | `clip` (ref), `volume`, `pitch` (f32), `loop`, `play_on_awake`, `mute` (bool), `priority` (i32), `spatial_blend` (f32), `min_distance`, `max_distance` (f32, m), `rolloff` (`"logarithmic"`, `"linear"`, `"custom"`), `output` (ref) |

Enum strings are Unity's enum names in lower snake case: a `_` goes before an upper-case
letter that follows a lower-case letter or a digit, or that follows an upper-case letter
and comes before a lower-case one (`BlendProbes` → `blend_probes`, `CalculateMikk` →
`calculate_mikk`). Where C# has two names for one value (`Area` and `Rectangle`, `Color`
and `SolidColor`, `Fixed` and `AnimatePhysics`, `Once` and `Clamp`) `Enum.ToString` may
give either, so these are written by value from fixed lists, and a value outside the
list is its number as a string:

| Field | Values |
|---|---|
| light `type` | `"spot"`, `"directional"`, `"point"`, `"rectangle"`, `"disc"`, `"pyramid"`, `"box"`, `"tube"` |
| camera `clear_flags` | `"skybox"`, `"solid_color"`, `"depth"`, `"nothing"` |
| animator `update_mode` | `"normal"`, `"fixed"`, `"unscaled_time"` |
| animator `culling_mode` | `"always_animate"`, `"cull_update_transforms"`, `"cull_completely"` |
| clip `wrap_mode` (§8.1) | `"default"`, `"once"`, `"loop"`, `"ping_pong"`, `"clamp_forever"` |
| model `index_format` (§7.3) | `"auto"`, `"uint16"`, `"uint32"` |
| model `material_import_mode` | `"none"`, `"import_standard"`, `"import_via_material_description"` |

**The field dump.** `fields` is what `SerializedObject` shows, walked with
`SerializedProperty.Next` (hidden fields included) in Unity's order. It skips
`m_ObjectHideFlags`, `m_CorrespondingSourceObject`, `m_PrefabInstance`, `m_PrefabAsset`,
`m_GameObject`, `m_Enabled`, `m_EditorHideFlags`, `m_Script`, `m_Name` and
`m_EditorClassIdentifier`. A field is:

```json
{"kind": "float", "name": "_startAlong", "type": "float", "value": -60}
```

`name` is `SerializedProperty.name`, `type` is `SerializedProperty.type` (Unity's own
name: `"float"`, `"PPtr<$Transform>"`, `"Section"`), and `kind` decides the shape of
`value`:

| `kind` | `value` |
|---|---|
| `int`, `char` | Integer (`type` tells `int`, `long`, `uint`, `byte`…) |
| `bool`, `string` | `true`/`false`; a string |
| `float` | `f32`, or `f64` when `type` is `"double"` |
| `enum` | `{"name": str or null, "value": i32}`. `name` is the declared name, `null` for a flags combination or an undeclared value |
| `layer_mask` | `u32` |
| `vec2`, `vec3`, `vec4`, `quat`, `color` | As in §3.1 |
| `vec2i`, `vec3i` | `[i32; n]` |
| `rect`, `recti` | `[x, y, width, height]` |
| `bounds` | bounds; `boundsi`: `{"position": [i32; 3], "size": [i32; 3]}` |
| `hash128` | 32 hex digits |
| `ref` | A reference (§5.2) |
| `curve` | `{"keys": [[time, value, in_tangent, out_tangent, in_weight, out_weight, weighted_mode], …], "post_wrap": i32, "pre_wrap": i32}`: `Keyframe`'s fields and `WrapMode`'s numbers |
| `gradient` | `{"alpha_keys": [[time, a], …], "color_keys": [[time, r, g, b], …], "color_space": i32, "mode": i32}` |
| `struct` | An array of fields (a nested `[Serializable]` class or struct; a `UnityEvent` is one: `m_PersistentCalls.m_Calls[]` with `m_Target`, `m_MethodName`, `m_Arguments`, `m_CallState`) |
| `array` | An array of values of the kind in `element_kind`, with Unity's element type in `element_type`: an element is the bare `value` of that kind (for `struct`, its array of fields). `element_kind` is absent when the array is empty. Arrays are always inline |
| `managed_ref` | `[SerializeReference]`: `null`, or `{"fields": [field], "managed_type": "<assembly> <full name>", "ref_id": i64}`. An id met again on the way down is written `{"ref_id": n}` alone |
| `unsupported` | The property type's name, with an `unsupported_property` diagnostic |

A real one, `CurvedTrack._sections` (an array of a struct of two floats):

```json
{
  "element_kind": "struct", "element_type": "Section",
  "kind": "array", "name": "_sections", "type": "Section",
  "value": [
    [{"kind": "float", "name": "Length", "type": "float", "value": 190},
     {"kind": "float", "name": "Turn", "type": "float", "value": 0}],
    [{"kind": "float", "name": "Length", "type": "float", "value": 15.707963},
     {"kind": "float", "name": "Turn", "type": "float", "value": 90}]
  ]
}
```

### 6.4 Scene settings

`render_settings` (R in scenes), from `RenderSettings`:

| Field | Type | Meaning |
|---|---|---|
| `fog` | bool | |
| `fog_mode` | str | `"linear"`, `"exponential"`, `"exponential_squared"` |
| `fog_color` | color | |
| `fog_density`, `fog_start`, `fog_end` | f32 | Density; metres for linear fog |
| `ambient_mode` | str | `"skybox"`, `"trilight"`, `"flat"`, `"custom"` |
| `ambient_sky`, `ambient_equator`, `ambient_ground` | color | `ambient_sky` is the flat color in `"flat"` |
| `ambient_intensity` | f32 | |
| `skybox` | ref | The sky material |
| `sun` | ref | The light chosen as the sun |
| `subtractive_shadow_color` | color | |
| `reflection_mode`, `reflection_intensity`, `reflection_bounces`, `custom_reflection` | str, f32, i32, ref | |

**Baked light.** `lighting` is `null` in version 1: the studied game bakes nothing. It
is where a later revision puts baked data: `lightmaps` (texture references per index,
which `lightmap_index` and `lightmap_scale_offset` of a renderer already address) and
`probes` (a `.tuxb` of kind 3 with positions and spherical-harmonic coefficients).

## 7. Meshes, models and skeletons

### 7.1 Mesh entries and the mesh binary

An entry of a document's `meshes`:

| Field | Type | | Meaning |
|---|---|---|---|
| `file_id` | fid | R | |
| `name` | str | R | `Mesh.name` (not unique: the studied game has six `Visual` in one file) |
| `origin` | str | R | `"model"` (an imported file), `"asset"` (saved by an Editor script: procedural), `"builtin"`, `"scene"` (stored in the scene file) |
| `data` | str or `null` | R | The `.tuxb` hash, or `null` with an `unreadable_mesh` diagnostic |
| `vertex_count`, `index_count` | u32 | R | |
| `source_index_format` | u32 | R | 16 or 32, as Unity stores it |
| `bounds` | bounds | R | `Mesh.bounds` |
| `submeshes` | [obj] | R | `index_start`, `index_count` (u32, into `IDX `), `topology` (`"triangles"`, `"quads"`, `"lines"`, `"line_strip"`, `"points"`), `bounds` |
| `bones_per_vertex` | u32 | R | `N` of the weight streams; 0 for a rigid mesh |
| `bind_pose_count` | u32 | R | |
| `blend_shapes` | [obj] | O | `name`, `frames`: `weight` (f32), `index` (u16, the stream index) |
| `readable` | bool | R | `Mesh.isReadable` |

The exporter reads a mesh whatever its Read/Write setting (the Editor allows it) and
never changes import settings. The mesh binary (kind 1) has these streams, in this
order, each present only if the mesh has the channel:

| Tag | Type × components | Count | Content |
|---|---|---|---|
| `POS ` | f32 × 3 | vertices | Positions, mesh space |
| `NRM ` | f32 × 3 | vertices | Normals |
| `TAN ` | f32 × 4 | vertices | Tangents; `w` is the bitangent's sign |
| `COL ` | u8 × 4 or f32 × 4 | vertices | Vertex colors `r g b a`, in the mesh's own format (`u8` is normalized) |
| `UV0 ` … `UV7 ` | f32 × 2, 3 or 4 | vertices | The channel's own dimension |
| `IDX ` | u32 × 1 | indices | Every submesh's indices, concatenated in submesh order, base vertex applied |
| `BIX ` | u16 × N | vertices | Bone indices, heaviest first; unused slots are 0 |
| `BWT ` | f32 × N | vertices | Bone weights for the same slots; unused slots are 0 |
| `BIND` | f32 × 12 | bones | Bind poses as `mat34` (`Mesh.bindposes`) |
| `BSDP`, `BSDN`, `BSDT` | f32 × 3 | vertices | One blend-shape frame's position, normal and tangent deltas; the entry's `index` is the frame's. Frame by frame in ascending index, each frame's `BSDP`, then `BSDN`, then `BSDT`. `BSDN` and `BSDT` are written only when one of the frame's deltas is not zero |

`N` is the largest number of influences on a vertex of this mesh (4 in the studied
game). Names, ids and bounds are not in the binary, so they do not defeat the
deduplication. The data is the Editor's own (left-handed, clockwise front faces, `v = 0`
at the bottom): nothing is flipped on the way out.

### 7.2 Hierarchy, skeleton and avatar

A model's hierarchy is its document's `objects`: the bones are ordinary objects, and
their `local` values are the rest pose. A skinned renderer's `bones[i]` names the object
that bind pose `i` belongs to. Objects that are neither bones nor renderers (sockets,
pivots) are there too: they are the markers of
[#180](https://github.com/vitorjordao/Trino/issues/180).

An entry of `avatars`:

| Field | Type | | Meaning |
|---|---|---|---|
| `file_id`, `name` | | R | |
| `is_human`, `is_valid` | bool | R | |
| `root_motion_bone` | str | O | Generic rigs. Default `""` |
| `human` | [obj] | O | Humanoid mapping: `human` (Unity's bone name, `"LeftUpperArm"`), `bone` (the transform's name, `"mixamorig:LeftArm"`) |
| `skeleton` | [obj] | O | `HumanDescription.skeleton`, the avatar's T-pose: `name`, `t`, `r`, `s` |
| `settings` | obj | O | `arm_stretch`, `leg_stretch`, `upper_arm_twist`, `lower_arm_twist`, `upper_leg_twist`, `lower_leg_twist`, `feet_spacing` (f32), `translation_dof` (bool) |

### 7.3 Model import settings

`model_import`, informative (the values are already applied to what is exported):
`global_scale`, `file_scale` (f32), `use_file_scale`, `use_file_units`,
`bake_axis_conversion` (bool), `animation_type` (`"none"`, `"legacy"`, `"generic"`,
`"human"`), `source_avatar` (ref), `import_blend_shapes`, `import_animation`,
`weld_vertices`, `optimize_bones` (bool), `mesh_compression`, `index_format`, `normals`,
`tangents`, `material_import_mode` (str; §6.3 has the two fixed lists),
`max_bones_per_vertex` (u32),
`external_objects` ([`type`, `name`, `target` (ref)]: the material remap).

## 8. Animation

### 8.1 Clips

An entry of `clips` (in a `clips/` document for a `.anim`, in a model's document for an
imported clip):

| Field | Type | | Meaning |
|---|---|---|---|
| `file_id`, `name` | | R | |
| `length` | f32 | R | Seconds |
| `frame_rate` | f32 | R | Frames per second |
| `loop` | bool | R | `AnimationClipSettings.loopTime` |
| `loop_pose` | bool | R | `loopBlend` |
| `cycle_offset` | f32 | O | Default 0 |
| `wrap_mode` | str | R | `"default"`, `"once"`, `"loop"`, `"ping_pong"`, `"clamp_forever"` |
| `legacy`, `human_motion`, `has_root_curves`, `has_motion_curves` | bool | R | |
| `root` | obj | R | The root-motion bake settings: `keep_original_orientation`, `keep_original_position_y`, `keep_original_position_xz`, `loop_blend_orientation`, `loop_blend_position_y`, `loop_blend_position_xz`, `height_from_feet`, `mirror` (bool), `orientation_offset_y` (degrees), `level` (m) |
| `average_speed` | vec3 | R | m/s |
| `average_angular_speed` | f32 | R | rad/s, as Unity gives it |
| `events` | [obj] | R | `time` (f32, s), `function` (str), `float` (f32), `int` (i32), `string` (str), `object` (ref) |
| `curves` | [obj] | R | Every binding that is not a Transform's: `path`, `component_type` (C# full name), `property`, and `curve` (§6.3) or `object_keys` ([`time`, `value` (ref)]). A material's or a blend shape's animation is here |
| `skipped_curves` | u32 | O | Animator bindings of a Humanoid clip (muscles, root, IK goals): only Unity evaluates them, and `samples` replaces them. Default 0 |
| `samples` | [obj] | R | One per rig the clip plays on (§8.2) |

### 8.2 Samples and the clip binary

A **rig** is the transform subtree under an Animator's GameObject, in the asset where
that Animator comes from (`GetCorrespondingObjectFromOriginalSource`; for an Animator
that exists only in a scene, such as one added to a model's instance there, the scene
object). A clip is sampled on every rig whose Animator, anywhere in the export, has a
controller that uses the clip; the export's configuration can add pairs for controllers
assigned from code (`-trinoExportClipPairs`). A clip that neither names has an empty
`samples`: its curves and events are still exported.

| `samples` field | Type | Meaning |
|---|---|---|
| `rig` | ref | The rig's root GameObject, always in the asset form. For a scene-only rig, `guid` is the scene's and `file_id` the object's id in the scene's document |
| `joints` | [id] | Every object of the subtree, the root first, in the rig document's `objects` order |
| `frame_count` | u32 | `floor(length × frame_rate + 0.5) + 1`, computed in `f64` from the two `f32` values; a `frame_rate` of 0 or less counts as 30 |
| `data` | str | The `.tuxb` hash |
| `missing_paths` | [str] | Transform bindings of the clip with no object in the rig |

Frame `i` is the pose at `min(i / frame_rate, length)`. The exporter instantiates the
rig in a preview scene (the project's scenes and assets are never touched), and for each
frame resets every joint to its rest `local`, samples the clip
(`AnimationMode.SampleAnimationClip`) and reads each joint's `localPosition`,
`localRotation` and `localScale`. A Humanoid clip therefore comes out as plain transforms
of the same skeleton, and joint 0 (the rig's root) carries the root motion as Unity
applies it.

The clip binary (kind 2) has one stream:

| Tag | Type × components | Count | Content |
|---|---|---|---|
| `TRS ` | f32 × 10 | `frame_count × joints` | Frame by frame, joint by joint: `t` (3), `r` (4, `x y z w`), `s` (3), local to the parent |

### 8.3 Animator controllers

An entry of `controllers`, written for an asset whose main object is an
`AnimatorController` (an `AnimatorOverrideController` is a `data/` document, §9.4):

| Field | Type | Meaning |
|---|---|---|
| `file_id`, `name` | | |
| `parameters` | [obj] | In order: `name`, `type` (`"float"`, `"int"`, `"bool"`, `"trigger"`), `default_float` (f32), `default_int` (i32), `default_bool` (bool) |
| `layers` | [obj] | In order: `name`, `default_weight` (f32), `blending` (`"override"`, `"additive"`), `avatar_mask` (ref), `ik_pass` (bool), `synced_layer` (i32, −1 when none), `machine` |

A `machine`: `name`, `default_state` (str or `null`), `states`, `machines` (the
sub-state machines, recursive), `any_state_transitions`, `entry_transitions`.

| State field | Type | Meaning |
|---|---|---|
| `name`, `tag` | str | A state's name is unique in its machine |
| `motion` | obj or `null` | `{"clip": ref}` or `{"blend_tree": …}` |
| `speed`, `cycle_offset` | f32 | `speed` is negative for a clip played backwards |
| `speed_parameter`, `time_parameter`, `cycle_offset_parameter`, `mirror_parameter` | str | `""` when not driven by a parameter |
| `mirror`, `write_defaults`, `foot_ik` | bool | |
| `position` | vec2 | The node's place in the Animator window |
| `transitions` | [obj] | In order (the order is the priority) |

| Transition field | Type | Meaning |
|---|---|---|
| `to_state` | str or `null` | The destination state, as machine names and the state name joined by `/` from the layer's root machine |
| `to_machine` | str or `null` | A destination state machine, the same way |
| `to_exit` | bool | |
| `conditions` | [obj] | All must hold: `parameter`, `mode` (`"if"`, `"if_not"`, `"greater"`, `"less"`, `"equals"`, `"not_equal"`), `threshold` (f32) |
| `has_exit_time` | bool | |
| `exit_time` | f32 | Normalized time |
| `fixed_duration` | bool | `duration` in seconds when true, normalized when false |
| `duration`, `offset` | f32 | |
| `interruption` | str | `"none"`, `"source"`, `"destination"`, `"source_then_destination"`, `"destination_then_source"` |
| `ordered_interruption`, `can_transition_to_self`, `mute`, `solo` | bool | |

A blend tree: `name`, `type` (`"simple_1d"`, `"simple_directional_2d"`,
`"freeform_directional_2d"`, `"freeform_cartesian_2d"`, `"direct"`), `parameter`,
`parameter_y` (str), `automatic_thresholds` (bool), `min_threshold`, `max_threshold`
(f32), `children`: `motion` (as above, recursive), `threshold` (f32), `position` (vec2),
`time_scale`, `cycle_offset` (f32), `direct_parameter` (str), `mirror` (bool).

## 9. Materials, textures and audio

### 9.1 Materials

An entry of `materials`:

| Field | Type | | Meaning |
|---|---|---|---|
| `file_id`, `name` | | R | |
| `shader` | obj | R | `name` (`"Universal Render Pipeline/Lit"`), `ref` (the shader asset) |
| `parent` | ref | O | A material variant's parent. Default `null` |
| `render_queue` | i32 | R | The effective queue |
| `custom_render_queue` | i32 | R | −1 when the shader's is used |
| `keywords` | [str] | R | Enabled keywords, sorted |
| `disabled_passes` | [str] | R | Sorted. Read from the serialized material (`disabledShaderPasses`), not asked pass by pass |
| `instancing`, `double_sided_gi` | bool | R | |
| `tags` | [obj] | R | Overridden tags: `name`, `value` |
| `properties` | [obj] | R | Every property the shader declares, in the shader's order |
| `state` | obj | R | Render state read from well-known properties |
| `urp` | obj | O | Only for `Universal Render Pipeline/Lit`, `Simple Lit`, `Unlit` and `Baked Lit` |

A property: `name`, `type`, `flags` ([str], the shader's property flags in lower snake
case, sorted: `"hdr"`, `"main_texture"`, `"main_color"`, `"normal"`, `"no_scale_offset"`,
`"per_renderer_data"`, `"hide_in_inspector"`, `"gamma"`), and by type:

| `type` | Value fields |
|---|---|
| `color` | `value` (color, as authored: not converted to linear) |
| `vector` | `value` (vec4) |
| `float`, `range` | `value` (f32); `range` adds `min`, `max` |
| `int` | `value` (i32) |
| `texture` | `texture` (ref), `scale` (vec2, the tiling), `offset` (vec2), `dimension` (`"2d"`, `"3d"`, `"cube"`, `"2d_array"`) |

Values saved in the `.mat` for properties the current shader no longer declares are not
exported (a URP material usually drags `_MainTex` and `_Color` from an older shader).

**A material is exported as the Editor holds it, and the render pipeline may have
changed it on load.** URP validates a material the first time the Editor loads it:
keywords, the `RenderType` tag, the `MOTIONVECTORS` disabled pass. For a `.mat` that
happens at import. For a material stored inside another asset or a scene it happens in
whichever Editor session first loads it, and the Editor saves the asset when it quits:
the first export of such a project can differ from the second in exactly those
materials. The exporter never saves anything; it reports the assets that Unity changed
under it (`tools/unity/README.md` › Troubleshooting).

`state`, each `null` when the shader does not declare the property:

| Field | Type | From |
|---|---|---|
| `cull` | `"off"`, `"front"`, `"back"` | `_Cull`, `_CullMode` |
| `z_write` | bool | `_ZWrite` |
| `z_test` | str (`CompareFunction`'s name) | `_ZTest` |
| `src_blend`, `dst_blend`, `src_blend_alpha`, `dst_blend_alpha` | str (`BlendMode`'s name) | `_SrcBlend`, `_DstBlend`, `_SrcBlendAlpha`, `_DstBlendAlpha` |
| `alpha_clip` | bool | `_AlphaClip`, or the `_ALPHATEST_ON` keyword |
| `cutoff` | f32 | `_Cutoff` |

`urp`: `surface` (`"opaque"`, `"transparent"`), `blend` (`"alpha"`, `"premultiply"`,
`"additive"`, `"multiply"`), `double_sided` (bool, `cull` is off), `base_color` (color),
`base_map` (`texture`, `scale`, `offset`), `metallic`, `smoothness`, `bump_scale`,
`occlusion_strength` (f32), `normal_map`, `metallic_gloss_map`, `occlusion_map`,
`emission_map` (ref), `emission` (bool, the `_EMISSION` keyword), `emission_color`
(color, HDR), `receive_shadows` (bool), `queue_offset` (i32). A field the shader lacks
(Unlit has no metallic) is `null`.

### 9.2 Textures

A `textures/` document has `texture_import`, `textures` (the texture objects) and
`sprites`.

| `textures` field | Type | Meaning |
|---|---|---|
| `file_id`, `name` | | |
| `image` | str or `null` | The image file, relative to the export; `null` with an `unreadable_texture` diagnostic |
| `image_origin` | str | `"source"`, `"readback"`, or `"none"` when there is no image |
| `width`, `height` | u32 | As imported |
| `source_width`, `source_height` | u32 | Of the source file |
| `format` | str | The imported `TextureFormat` |
| `mip_count` | u32 | |

**The image.** When the source is a PNG or a JPEG, the image is that file, **copied byte
for byte** (`image_origin: "source"`), whatever the import settings: it is lossless,
deterministic and needs no graphics device, and the importer applies the settings it
cares about (maximum size, alpha) itself. Reading the imported texture back would bake
the platform's compression into the pixels. Only a texture with no such file (another
source format, or pixels stored in an asset) is read back and encoded as PNG
(`"readback"`), named `<slug>.<guid>.<file_id>.png`. A texture that cannot be read back
either (a cubemap, a texture array, one without a graphics device to copy it) has no
image: `image` is `null` and `image_origin` is `"none"`.

`texture_import`: `type` (`"default"`, `"normal_map"`, `"sprite"`, `"gui"`, `"cursor"`,
`"cookie"`, `"lightmap"`, `"single_channel"`…), `shape` (`"2d"`, `"cube"`…), `srgb`
(bool), `alpha_source` (`"none"`, `"from_input"`, `"from_gray_scale"`),
`alpha_is_transparency` (bool), `mipmaps` (bool), `filter` (`"point"`, `"bilinear"`,
`"trilinear"`), `wrap_u`, `wrap_v`, `wrap_w` (`"repeat"`, `"clamp"`, `"mirror"`,
`"mirror_once"`), `aniso` (i32), `max_size` (u32), `npot_scale` (str), `compression`
(str), `readable` (bool), `sprite_mode` (`"none"`, `"single"`, `"multiple"`,
`"polygon"`), `pixels_per_unit` (f32), `platforms` ([`target`, `overridden` (bool),
`max_size`, `format`, `compression`]): the importer's stored settings, one per build
target it has an entry for, sorted by `target` (so the list does not depend on which
platform modules the exporting Editor has installed).

An entry of `sprites`: `file_id`, `name`, `texture` (ref), `rect` (`[x, y, width,
height]`, pixels, origin at the bottom left), `pivot` (vec2, 0 to 1 inside the rect),
`border` (vec4: left, bottom, right, top, pixels), `pixels_per_unit` (f32).

### 9.3 Audio

An `audio/` document has `audio` (one entry: `file_id`, `name`, `file` (the copied
original), `channels` (u32), `frequency` (u32, Hz), `samples` (u32), `length` (f32, s))
and `audio_import`: `force_to_mono`, `load_in_background`, `ambisonic`, `preload` (bool),
`load_type` (`"decompress_on_load"`, `"compressed_in_memory"`, `"streaming"`),
`compression_format` (str), `quality` (f32, 0 to 1), `sample_rate_setting` (str),
`sample_rate_override` (u32). The file is never decoded or encoded again.

### 9.4 ScriptableObjects and other native assets

An entry of `scriptable_objects`: `file_id`, `name`, `script` (as in §6.3) and `fields`
(the dump of §6.3). An asset with several (a `VolumeProfile` and its overrides) lists
them all.

An entry of `native`: `file_id`, `name`, `type` (C# full name) and `fields`. It is the
dump of an asset object that has no section of its own: a `PhysicsMaterial`, an
`AvatarMask`, an `AnimatorOverrideController`. A reference to one resolves here by
`file_id`. (The state machines, states and transitions stored beside a controller are
not dumped: §8.3 holds them.) Unity's classless bookkeeping records
(the `PrefabInstance` entries of a prefab file, whose C# type is plain
`UnityEngine.Object`) are not written: §6.2 already says what they say.

## 10. A complete example

A scene of three objects: a ramp with a rotated box collider, an instance of a prefab
with one override beyond the default ones, and a camera rig whose script references the
ramp. It is compacted (§3.1), and the instance's transform modifications are left out.

```json
{
  "guid": "5d2c1f0e9a8b7c6d5e4f3a2b1c0d9e8f",
  "importer": "DefaultImporter",
  "kind": "scenes",
  "lighting": null,
  "objects": [
    {
      "components": [
        {"id": "7001-0", "kind": "box_collider",
         "props": {"center": [0, 0, 0], "exclude_layers": 0, "include_layers": 0, "is_trigger": false,
                   "layer_override_priority": 0, "material": null, "size": [4, 0.2, 2]},
         "type": "UnityEngine.BoxCollider"}
      ],
      "id": "7000-0",
      "local": {"r": [0, 0, 0.25881904, 0.9659258], "s": [1, 1, 1], "t": [2, 1, 0]},
      "name": "Ramp", "parent": null, "path": "Ramp", "tag": "Ground",
      "world": [0.8660254, -0.5, 0, 2, 0.5, 0.8660254, 0, 1, 0, 0, 1, 0]
    },
    {
      "components": [
        {"id": "4300002-1580642", "kind": "mesh_filter",
         "props": {"mesh": {"file_id": "4300000", "guid": "0a1b2c3d4e5f60718293a4b5c6d7e8f9", "type": "UnityEngine.Mesh"}},
         "source": "4300002", "type": "UnityEngine.MeshFilter"},
        {"id": "8428003339128106258-1580642", "kind": "mesh_renderer",
         "props": {"bounds_local": {"center": [0, -0.4, 0], "extents": [0.3, 0.4, 0.3]},
                   "bounds_world": {"center": [7.5, 15.08, 3.2], "extents": [0.3, 0.4, 0.3]},
                   "cast_shadows": "off", "light_probes": "blend_probes", "lightmap_index": -1,
                   "lightmap_scale_offset": [1, 1, 0, 0],
                   "materials": [{"file_id": "2100000", "guid": "95871ef44d25f865cb82b75d82d09d06", "type": "UnityEngine.Material"}],
                   "receive_shadows": true, "reflection_probes": "blend_probes",
                   "rendering_layer_mask": 1, "sorting_layer_id": 0, "sorting_order": 0},
         "source": "8428003339128106258", "type": "UnityEngine.MeshRenderer"}
      ],
      "id": "942223618672288476-1580642",
      "instance": {
        "added_components": [], "added_objects": [],
        "asset": {"file_id": "942223618672288476", "guid": "58bbcf84ec2525a29b92dcd8aac2f2ce", "type": "UnityEngine.GameObject"},
        "asset_kind": "prefab",
        "modifications": [
          {"object": null, "property": "m_Name",
           "target": {"file_id": "942223618672288476", "guid": "58bbcf84ec2525a29b92dcd8aac2f2ce", "type": "UnityEngine.GameObject"},
           "target_path": "", "value": "Lustre_07.5"},
          {"object": null, "property": "m_CastShadows",
           "target": {"file_id": "8428003339128106258", "guid": "58bbcf84ec2525a29b92dcd8aac2f2ce", "type": "UnityEngine.MeshRenderer"},
           "target_path": "", "value": "0"}
        ],
        "removed_components": [], "removed_objects": []
      },
      "local": {"r": [-0, -0, -0, 1], "s": [1, 1, 1], "t": [7.5, 15.48, 3.1999998]},
      "name": "Lustre_07.5", "parent": null, "path": "Lustre_07.5",
      "prefab": {"root": "942223618672288476-1580642", "source": "942223618672288476"},
      "world": [1, 0, 0, 7.5, 0, 1, 0, 15.48, 0, 0, 1, 3.1999998]
    },
    {
      "components": [
        {"fields": [
           {"kind": "ref", "name": "_target", "type": "PPtr<$Transform>",
            "value": {"object": "7000-0", "type": "UnityEngine.Transform"}},
           {"kind": "curve", "name": "_ease", "type": "AnimationCurve",
            "value": {"keys": [[0, 0, 0, 0, 0.33333334, 0.33333334, 0], [1, 1, 0, 0, 0.33333334, 0.33333334, 0]],
                      "post_wrap": 2, "pre_wrap": 2}}
         ],
         "id": "330585549-0", "kind": "script",
         "script": {"assembly": "Game.Runtime", "class": "Game.Cameras.TrackCamera", "file_id": "11500000",
                    "guid": "0123456789abcdef0123456789abcdef", "path": "Assets/Game/Scripts/Camera/TrackCamera.cs"},
         "type": "Game.Cameras.TrackCamera"}
      ],
      "id": "330585543-0",
      "local": {"r": [0, 0, 0, 1], "s": [1, 1, 1], "t": [12.5, 8, -16]},
      "name": "CameraRig", "parent": null, "path": "CameraRig",
      "world": [1, 0, 0, 12.5, 0, 1, 0, 8, 0, 0, 1, -16]
    }
  ],
  "path": "Assets/Scenes/Example.unity",
  "render_settings": {"ambient_mode": "trilight", "fog": true, "fog_end": 110, "fog_mode": "linear", "fog_start": 30}
}
```

Notes on it: `_target` is a field of type `Transform`, which is not a component in this
format, so the reference names the object and keeps the type. `render_settings` is
shortened here; a real one has every field of §6.4.

## 11. What the importer writes

What `cargo xtask unity import` (#173) makes of each part. **today** means the engine
has the destination now; **needs #N** means the data waits in the side file named until
that issue lands. Side files sit next to what they describe, under the project's
generated folders, and are RON.

| Export | Trino | State |
|---|---|---|
| `manifest.json` diagnostics, counts | The import report | today |
| `project.json` layers, collision matrix | `assets/physics.ron` (`layers`, `ignore`); at most 16 layers | today |
| `project.json` gravity, fixed step | Constants in the game crate; `FixedStep` | needs [#182](https://github.com/vitorjordao/Trino/issues/182) |
| Scene document | `scenes/<name>.scene.ron` (`version`, `name`, `requires`, `environment`, `entities`) and a `[scenes.*]` entry | today |
| Object: `name`, `path` | `Entity.name`, kept and made unique in the scene from `path` | today |
| Object: `local` | `transform: (pos, rot, scale)`: `t` and `s` copied, `r` converted to Euler degrees with `R = Rz·Ry·Rx` ([MIGRATING.md §3.1](MIGRATING.md#31-coordinates)) | today |
| Object: `world` | Nothing written: the audit compares it with the resolved scene, 1 mm | today |
| Object: `active` | `visible: false`, and the entity's collider dropped | today |
| Object: `tag`, `layer`, script classes | `tags` (`ground`, `unity:<Class>`), by the project's rules file | today |
| Object: `static_flags` | The report's merge proposal (static meshes by material and cell) | today |
| `instance` whose modifications are the defaults, the name, materials or visibility | `prefab: Some((path: "prefabs/<name>", overrides: [(target, material, tint, visible)]))`, the target being `target_path` | today |
| `instance` that changes child transforms, colliders, shadows or script fields, or adds and removes parts | Unpacked into plain entities, with the reason in the report | needs [#175](https://github.com/vitorjordao/Trino/issues/175) |
| Prefab and model documents | `prefabs/<name>.prefab.ron` | today |
| `mesh_filter` + `mesh_renderer`, one material | `model: Some((path: "models/<name>", material: Some("materials/<name>")))` | today |
| The same with several materials | One child entity and one model per submesh | needs [#177](https://github.com/vitorjordao/Trino/issues/177) |
| `cast_shadows`, `receive_shadows` | `shadow: Some((cast, receive))` | today |
| Mesh binary: `POS `, `NRM `, `COL `, `UV0 `, `IDX ` | A `.glb` master under `assets/shared/models/` and a `[models.*]` entry (`texture`, `groups`). At most 65,535 vertices per model; `v` flipped to glTF's top-left origin; quads split | today |
| Mesh binary: handedness and winding | Copied as they are: no mirror, no index flip. The `[models.*]` entry says so once the bake has the option | needs [#171](https://github.com/vitorjordao/Trino/issues/171) |
| Mesh binary: `TAN `, `UV1 `…, blend shapes | Not written; `<model>.mesh-extra.ron` lists what was dropped | needs [#188](https://github.com/vitorjordao/Trino/issues/188), [#191](https://github.com/vitorjordao/Trino/issues/191) |
| `skinned_mesh_renderer`, `BIX `, `BWT `, `BIND` | The `.glb`'s skin; `skinning = "smooth"` keeps 2 weights; 32 joints | today; 4 weights and more joints need [#178](https://github.com/vitorjordao/Trino/issues/178) |
| Model objects that are not bones (sockets) | `<model>.markers.ron`: name, parent joint, local matrix | needs [#180](https://github.com/vitorjordao/Trino/issues/180) |
| Avatar (`human`, `skeleton`) | The `ik` joint names of `[models.*]`; the rest in `<model>.rig.ron` | today for `ik` |
| Clip `samples` | Animations in the model's `.glb`, one key per frame; `anim_fps` = `frame_rate`, `once`, `root_motion`, `anim_compression` (TMDL `ANMC`) | today up to 32 joints; needs #178 |
| Clip `events` | `events.<clip>` of `[models.*]` | today |
| Clip `curves` | `<model>.curves.ron` | needs [#186](https://github.com/vitorjordao/Trino/issues/186) for scrolling UVs; the rest is game code |
| Controller | `assets/anim/<name>.anim.ron`: states, parameters, transitions, 1D and 2D blends, layers. Sub-state machines are flattened, `int` parameters become floats, both reported | today |
| `box_collider`, `sphere_collider`, `capsule_collider` (direction Y) | `collider: Some((shape: Box(size) / Sphere / Capsule, offset: center, trigger))` | today |
| A box collider under a rotation that is not a multiple of 90° | `Ramp` when it is one, else a 12-triangle mesh collider | needs [#181](https://github.com/vitorjordao/Trino/issues/181) |
| `mesh_collider` | `Mesh("models/<name>")` with `collision = "visual"`, or `"auto-hull"` when `convex` | today |
| `capsule_collider` on X or Z, physics materials, `rigidbody` | `<scene>.physics-extra.ron` and the report | game code |
| `character_controller` | `character: Some((height, radius, max_slope_deg, step_height))` | today |
| The sun (`render_settings.sun`, else the first directional light) | `environment.light` (`dir` = the rotated +Z, `color`) | today |
| Point and spot lights | `<scene>.lights.ron`: position, color, intensity, range, cone | needs [#176](https://github.com/vitorjordao/Trino/issues/176) |
| `camera` (the one tagged `MainCamera`) | `environment.camera` (`eye`, `target`, `fov`); near and far in the report | today; near needs [#193](https://github.com/vitorjordao/Trino/issues/193) |
| `render_settings` fog | `environment.fog` (linear `near`, `far`, `color`); exponential fog is reported | today |
| `render_settings` ambient | `light.ambient_color` and `ground_color`; the equator color is reported | needs [#187](https://github.com/vitorjordao/Trino/issues/187) |
| Volume profiles (bloom, vignette, tonemapping, color adjustments) | `environment.post` | today; the Neutral curve needs #187 |
| `lod_group` | `model.lod` | today |
| `audio_source` | `sound: Some((path, radius, volume))` | today |
| `other` components (particles, trails, lines, probes, uGUI) | `<scene>.components.ron`, the dump as it is | by hand; trails and lines need [#192](https://github.com/vitorjordao/Trino/issues/192) |
| `script` components | By the rules file: a tag, a collider, nothing, or an entry of `<scene>.props.ron` (`kind`, typed fields, references as entity names) | needs [#174](https://github.com/vitorjordao/Trino/issues/174) |
| ScriptableObjects | `assets/shared/data/<name>.ron` and a `[blobs.*]` entry | today as a blob; typed tables need [#184](https://github.com/vitorjordao/Trino/issues/184) |
| Material with `urp` | `assets/materials/<name>.material.ron`: `tint` (base color), `texture`, `shading` (`Unlit` for Unlit), `emissive`, `double_sided`, `gloss` (smoothness), `blend`, `filter`. Tiling and offset are baked into the model's UVs | today; HDR emission and metallic need #186 |
| Material with another shader | A placeholder `material.ron`, and the properties in the report | by hand ([MIGRATING.md §3.5](MIGRATING.md#35-materials-and-shaders)) |
| Texture image and settings | A PNG under `assets/shared/sprites/` and a `[sprites.*]` entry (`mipmaps`; resized to a power of two when mipmapped, and to `max_size`) | today; `wrap` needs #186 |
| Sprites | `[sprites.*]` entries per rect | today |
| Audio file and settings | A WAV master and a `[sounds.*]` or `[music.*]` entry; an Ogg source is decoded once | today, mono; needs [#197](https://github.com/vitorjordao/Trino/issues/197), [#198](https://github.com/vitorjordao/Trino/issues/198) |
| `lighting` | Nothing | not planned |

**Why a `.glb` master and not TMDL.** The manifest's `[models.*]` takes a master file
(`.glb`, `.gltf` or `.prim.ron`) and the bake turns it into TMDL per platform, applying
the entry's options (texture, AO, grading, clip compression) on the way. A TMDL written
by the importer would skip all of that and could not be listed in the manifest. So the
importer writes a `.glb` with Unity's coordinates and index order **as they are**: the
bake copies glTF data into the engine's left-handed world without converting, which is
exactly what data that is already left-handed needs. This is not a glTF round trip, and
nothing is mirrored. `xtask` already writes `.glb` files by hand (`showcase_assets.rs`).

## 12. The fixture and the validator

### 12.1 The fixture project

`tools/unity/fixture/` is a minimal Unity 6.3 (6000.3) URP project whose export is the
acceptance test of #172 and the input of #173's tests. Everything in it is authored
here: the two FBX files by a Blender script, the images and the sound by a few lines of
Python (`tools/unity/fixture/authoring/`), and the scene, prefabs, materials, clips and
controllers by an Editor script (`Assets/Editor/FixtureBuilder.cs`), so the project can
be rebuilt from text. It contains:

| Content | It exercises |
|---|---|
| A scene with an object rotated about three axes, one at the gimbal case (90° about Y), one with a negative scale, one under a non-uniformly scaled, rotated parent | `local`, `world`, the importer's rotation conversion and audit |
| Two siblings with the same name, and a name with `/`, `#`, a trailing space and a non-ASCII letter | `path`, slugs, string escaping |
| Prefab `B` nested in prefab `A`; a scene instance of `A` that renames the root, moves a child of `B`, changes a material, removes a component and adds a child object and a component | `prefab`, `instance`, every override list, ids inside instances |
| A model prefab (a prefab whose root is an FBX instance) and a prefab variant | `asset_kind` |
| An asymmetric mesh (a letter F, one-sided) with two submeshes and two materials, from an FBX | Submeshes, handedness, winding, UV origin |
| A mesh built by an Editor script and saved in a `.asset` with a material beside it, with vertex colors and UV1; and a built-in cube | `origin`, sub-assets, `COL `, `UV1 `, built-in resources |
| Two objects with identical generated meshes | Deduplication by hash |
| A Humanoid character (more than 32 bones, 4 weights) with a skinned mesh, a Humanoid `.anim` with root motion and one event, and a generic clip inside an FBX | Avatars, `BIX `/`BWT `/`BIND`, clip samples, events |
| A clip that animates a material property | `curves` |
| A controller with two layers, a float and a trigger parameter, a transition with a condition and an exit time, a 1D blend tree and an any-state transition | §8.3 |
| A box collider on an object rotated 30°, a sphere, a capsule on X, a convex and a concave mesh collider, a trigger, a rigidbody, a character controller | Colliders and bodies |
| A directional, a point and a spot light; a camera; a LOD group; a particle system; a trail; an audio source with an Ogg clip; a Canvas with an image and a text; a global Volume with bloom | The typed kinds and the dump |
| A MonoBehaviour with: `int`, `long`, `float`, `double`, `bool`, `string`, an enum and a flags enum, `Vector3`, `Quaternion`, `Color`, `LayerMask`, an `AnimationCurve` with a constant (infinite) tangent and a weighted key, a `Gradient`, an array of a struct, a `List<float>`, an empty array, a `UnityEvent` with one call, a `[SerializeReference]` field, and references to another object, to a component of another object, to an object inside a prefab instance, to a prefab, to a material, to a sprite, and a missing one | Every `kind` of §6.3 and every reference form |
| A ScriptableObject referencing another | `data/` |
| A URP Lit material (transparent, two-sided, emissive, with tiling), an Unlit one, and one with a custom shader | `properties`, `state`, `urp` |
| A PNG with a sprite sheet (two rects, a border), and a JPEG with a size override on one platform | §9.2 |

The fixture's export is committed beside it (`tools/unity/fixture-export/`, written by
the command in [tools/unity/README.md](../../tools/unity/README.md)), so the importer's
tests need no Unity. `xtask/tests/unity_export.rs` reads each row of the table out of it.

### 12.2 `cargo xtask unity check-export <dir>`

`cargo xtask unity check-export <dir> [--against <other-dir>] [--json]`. The validator
runs the groups in order, stops at the first one that has errors, and names the group,
the failure, the file and the id. `--json` prints the report as one canonical JSON
value: `ok`, `passed` and `failed` (group names), `errors` and `warnings` (`group`,
`code`, `file`, `at`, `message`), and a `summary` of counts. The reader and the checks
are the `trino-unity` crate.

1. **`manifest`.** `format` and `format_version` are known; the lists are sorted as
   §4.1 says; every `file` exists and is a plain path inside the export; no GUID or file
   is listed twice; each document says the `kind`, `guid`, `path` and `main` the
   manifest lists for it and sits in its kind's directory; every file under the export
   is listed (documents in `assets` or `scenes`, binaries in `bins`, images and audio by
   their documents); no `error` diagnostic.
2. **`text`.** UTF-8 without BOM, `\n` only, one final newline; the file parses; keys
   are `[a-z0-9_.]+`, sorted and unique; every number has one of §3.1's shapes; the
   bytes are exactly the canonical form of the value; required fields are present with
   the right types; enum strings are known (an unknown one is a warning, for forward
   compatibility).
3. **`ids`.** Unique per document; `parent` exists and comes earlier, and the objects
   are in depth-first order; `path` is unique and is what the names and the sibling
   order give; `file_id`s are signed integers, unique per section and in ascending
   order.
4. **`transforms`.** Every value is finite; every quaternion has length 1 ± 1e-3. For
   every object, the parent's `world` times the matrix of `local` equals `world`:
   translation within `1e-4 + 1e-5·|value|` m, each basis element within
   `1e-4 × max(column length, 1)`. This pins the matrix layout, the quaternion order and
   the hierarchy at once.
5. **`references`.** A local reference names an object or component of the document,
   and a component's `object` owns it. An asset reference's `guid` is in `assets` or
   `scenes` and its `file_id` is in the section of its `type`, or the pair is in
   `external`. A script's description names a pair of `external`.
6. **`prefabs`.** `prefab.root` is an object with `instance`, above the member;
   `source` and every `target` resolve in the asset's document, and `target_path` is
   where the target is there; added ids exist, an added object is not a member of the
   instance and an added component has no `source`.
7. **`binaries`.** The name is the SHA-256 prefix of the content and the size is the
   one in `bins`; the header, the table, the offsets, the alignment and the zero padding
   are as in §3.2; the file's length is the header's; no stream overlaps another; the
   kind is the one `bins` and the naming document say. A binary no document names is a
   warning.
8. **`meshes`.** The streams are in §7.1's order with its types; their counts equal
   `vertex_count`, `index_count` and `bind_pose_count`; the submesh ranges tile `IDX `
   without overlap and are a multiple of the topology's size; every index is below
   `vertex_count`; `BIX ` is below `bind_pose_count`; each vertex's weights add up to
   1 ± 1e-3; no position is non-finite. A skinned renderer has as many `bones` as its
   mesh has bind poses.
9. **`animation`.** A clip's time can be counted: `length` is finite and not negative,
   `frame_rate` is finite, and the count fits the `u32` of `frame_count` (`bad_clip_time`;
   it is checked for every clip, with samples or not). `frame_count` is §8.2's formula; `joints` are the rig's subtree in
   its document's order, the root first; `TRS ` is `f32 × 10` with
   `frame_count × joints` elements; sampled rotations have length 1 ± 1e-3. A
   controller's parameters and its states (per machine) are unique, its transitions and
   blend trees name states, machines and parameters that exist, its clips resolve.
10. **`media`.** An image file exists and has a PNG or JPEG signature, and a PNG's own
    size is the entry's `source_width` × `source_height`; a sprite's rect is inside its
    texture; an audio file exists.
11. **`determinism`.** `--against <other-dir>` compares two exports byte for byte and
    lists the files that differ.

The failures, by name (what `code` holds, and what a test of the validator expects):

| Group | Codes |
|---|---|
| `manifest` | `missing_manifest`, `bad_manifest`, `unknown_format`, `unknown_version`, `unsorted_manifest`, `error_diagnostic`, `missing_file`, `duplicate_guid`, `bad_file_name`, `duplicate_file`, `manifest_mismatch`, `unlisted_file` |
| `text` | `bom`, `bad_utf8`, `bad_line_ends`, `bad_final_newline`, `bad_json`, `bad_key`, `duplicate_key`, `unsorted_keys`, `non_canonical_json`, `missing_field`, `bad_field` |
| `ids` | `duplicate_id`, `bad_parent`, `bad_order`, `bad_path`, `duplicate_file_id`, `bad_file_id`, `unsorted_section` |
| `transforms` | `non_finite_transform`, `bad_quaternion`, `world_mismatch` |
| `references` | `dangling_reference`, `wrong_owner` |
| `prefabs` | `bad_prefab_root`, `dangling_source`, `dangling_target`, `bad_target_path`, `bad_added` |
| `binaries` | `missing_file`, `hash_mismatch`, `bad_bin_size`, `bad_tuxb`, `bad_bin_kind`, `missing_bin` |
| `meshes` | `bad_stream_order`, `bad_stream_layout`, `bad_stream_count`, `bad_submesh_range`, `index_out_of_range`, `non_finite_position`, `bone_index_out_of_range`, `bad_weights`, `bone_count_mismatch` |
| `animation` | `bad_clip_time`, `bad_frame_count`, `bad_joints`, `bad_sample_count`, `bad_stream_layout`, `bad_sample_rotation`, `duplicate_state`, `dangling_state`, `duplicate_parameter`, `dangling_parameter`, `bad_synced_layer` |
| `media` | `missing_image`, `bad_image`, `sprite_out_of_bounds`, `missing_file` |
| `determinism` | `differs` |

Warnings, never errors: `material_count_mismatch` (a renderer with more or fewer
materials than its mesh has submeshes: Unity allows it), `large_mesh` (over 65,535
vertices), `large_skeleton` (over 32 joints), `empty_bones` (a skinned renderer with no bones for
its bind poses: the hierarchy was optimized away), `non_uniform_scale`, `negative_scale`,
`unknown_enum`, `unused_bin`.
