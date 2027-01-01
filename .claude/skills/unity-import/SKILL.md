---
name: unity-import
description: Bring a Unity project's content to Trino — the Unity exporter package (`tools/unity/exporter`, batch mode `-executeMethod Trino.UnityExport.Exporter.Run`, Tools › Trino › Export Project), the neutral format it writes (`trino-unity-export` version 2, `docs/unity/EXPORT_FORMAT.md`: canonical JSON + `.tuxb` binaries), validating an export with `cargo xtask unity check-export`, reading one from Rust with the `trino-unity` crate, re-exporting or rebuilding the fixture project, and the Unity traps met on the way. Use for "export from Unity", "port a Unity game/scene/prefab", "Unity exporter", "check-export", "the export changed between runs", ".tuxb", or when changing `tools/unity/`, `crates/unity/` or the export format.
---

# unity-import (GitHub #172 the export, #173 the importer)

Porting a Unity game's content is two tools. The first: a Unity Editor package writes
everything only the Editor can resolve into a neutral folder, and a validator holds that
folder to the format. The second, `cargo xtask unity import` (#173, `docs/unity/IMPORT.md`),
turns an export into scenes, prefabs, models, materials and textures, audits every
entity's world position against the export (1 mm) and writes a report. Skinned meshes,
clips, controllers and audio are its second part.

| Path | What |
|---|---|
| `tools/unity/exporter/` | The Unity package `com.trino.unity-export` (Editor-only C#, public Editor APIs) |
| `tools/unity/fixture/` | A minimal Unity 6000.3 URP project covering the format (spec §12.1) |
| `tools/unity/fixture-export/` | Its export, checked in: what every test reads, so tests need no Unity |
| `tools/unity/README.md` | Install, command line, options, troubleshooting, the fixture's commands |
| `docs/unity/EXPORT_FORMAT.md` | The format: the contract between the exporter and the importer |
| `crates/unity/` | `trino-unity`: the reader and the checks (host only, no dependencies) |
| `xtask/src/unity.rs` | `cargo xtask unity check-export`, and the dispatch of `import` |
| `xtask/src/unity_import/` | The importer: `convert.rs` (objects, prefab instances, colliders, props), `assets.rs` + `mesh.rs` (models, materials, textures), `audit.rs` (the 1 mm check), `rules.rs`, `names.rs`, `math.rs`, `report.rs`, `mod.rs` (the plan, the manifest block, the incremental write) |
| `xtask/tests/unity_export.rs`, `crates/unity/tests/check.rs` | The fixture's facts, damaged copies, an export written by hand from the spec |
| `xtask/tests/unity_import.rs` | The importer over the fixture: scene and physics checks, the audit and a planted error, identical reruns, the rules file, colliders, submesh split, prefab fit and unpack |

## Import an export

```
cargo xtask unity import <export> --project <dir> [--rules rules.ron] [--strict] [--json]
cargo xtask unity import <export> --project <dir> --plant Parent/Child=5   # the audit must fail; nothing is written
```

Read `docs/unity/IMPORT.md` for what each part becomes. Rules to keep when changing it:

- **Never a glTF round trip that mirrors:** the `.glb` holds Unity's data as it is; only the
  texture `v` is flipped.
- **The engine's `sin`/`cos` are a polynomial** (1e-3): a far child of a turned parent is off
  by centimetres, so a plain entity's local position is solved against the engine's own
  parent matrix, and a prefab instance that still fails the audit is unpacked.
- **Everything is deterministic:** no dates, no machine paths, sorted maps; names that collide
  take a hash of their identity, never a counter in visit order. The tests compare two runs.
- **Only the generated block of `assets/manifest.toml` is rewritten**; a name the project
  declares itself is an error. `assets/unity-import/index.txt` lists what to remove on a re-run.
- A new kind of conversion is a report line first: nothing is dropped without one.
- **Normal, metallic and occlusion maps are fields** (ADR 0121, `xtask/src/unity_import/maps.rs`): a normal
  map goes over with `kind = "normal"`, the other two become one `<names>-orm` picture with `kind = "orm"`,
  and the material gets `maps:`. What can't go is a report line: a side that is no power of two, a
  gray height Unity turns into normals itself, a smoothness kept in the base map's alpha. A material
  with maps and no base map takes `sprites/maps-white`, or its model would lose the texture coordinates.

## Export a project

Add the package to the Unity project (`"com.trino.unity-export": "file:<abs
path>/tools/unity/exporter"` in `Packages/manifest.json`, or copy the folder under
`Assets/`), close the Editor, then:

```
~/Unity/Hub/Editor/6000.3.24f1/Editor/Unity -batchmode -projectPath /abs/Project \
    -executeMethod Trino.UnityExport.Exporter.Run \
    -trinoExportOut /abs/export -quit -logFile /abs/export.log
cargo xtask unity check-export /abs/export
```

- `-trinoExportOut` is **absolute**, and empty or an earlier export.
- `-trinoExportRoots Assets` (folders exported whole), `-trinoExportScenes
  build|all|<paths>`, `-trinoExportOnly <text>` (one level first), `-trinoExportClipPairs
  <clip=rig,...>` (a clip no Animator plays on a rig).
- Exit 0 valid, 1 failed or an `error` diagnostic, 2 no usable `-trinoExportOut`. The
  log's `[TrinoExport]` lines are the progress and the reason.
- What the command line names is checked before the folder is touched.
- Read `manifest.diagnostics` after every export: it lists what could not be
  represented (`missing_script`, `missing_reference`, `unsupported_property`, …).

Never run two Unity instances on one project, and never an export while someone has
the project open in the Editor.

## Validate and read an export

```
cargo xtask unity check-export <dir>                      # groups 1-10 of spec §12.2
cargo xtask unity check-export <dir> --against <other>    # + byte-for-byte determinism
cargo xtask unity check-export <dir> --json               # one canonical JSON value
```

The groups run in order (manifest, text, ids, transforms, references, prefabs,
binaries, meshes, animation, media, determinism) and stop at the first with errors;
each error has a `code`, the file and the id. Spec §12.2 lists every code.

From Rust (`trino-unity`): `Export::load(dir)`, `export.scenes()`, `document(guid)`,
`doc.object(id)`, `doc.component(id)`, `doc.entry(section, file_id)`,
`export.resolve(&reference)` (`Resolved::{Object, Component, Entry, External, Missing,
Dangling}`), `export.read_bin(name)` + `tuxb::parse`. Numbers are kept as their text
(`Value::Num`), so a document written back is the same bytes.

## Change the exporter or the format

1. Edit the C# in `tools/unity/exporter/Editor/`. Keys are written sorted by
   `CanonicalJson`; a new enum goes through its explicit name table, never
   `ToString()` on a Unity enum whose names may change.
2. A format change edits `docs/unity/EXPORT_FORMAT.md` in the same commit (a new
   optional field raises `format_revision`; a removed or changed one raises
   `format_version`, spec §1.1), then the reader and the check in `crates/unity`.
3. Re-export the fixture **twice** and compare (the exact commands are in
   `tools/unity/README.md` › The fixture). A difference between two runs is a bug.
4. Review `git diff tools/unity/fixture-export` like a golden: it is text.
5. `cargo test -p trino-unity`, `cargo test -p xtask --test unity_export`,
   `cargo test -p trino-fuzz` (targets `tuxb`, `unity_json` and `unity_check`: the last one runs the whole validator over a folder of files).

Rebuilding the fixture itself (`FixtureBuilder.BuildAll`) gives the scene and the
prefabs new file ids: the export changes everywhere and the ids quoted in
`xtask/tests/unity_export.rs` must be updated. Do it only when the fixture needs new
content, and add to the builder instead of editing the built assets by hand.

Fixture assets are authored here: FBX by `authoring/generate_fbx.py` (Blender), images
and sound by `authoring/generate_media.py`. Nothing downloaded, no foreign licence.
`authoring/StressBuilder.cs` is the scale test (10,177 objects, 3,174 meshes); it lives
outside `Assets/` and its output (200 MB) is deleted after the run.

## What the exporter does that Unity's files do not give

- **Prefab instances expanded:** every object of an instance is in the hierarchy with
  its final values, and carries `prefab` (its `source` in the asset); the instance root
  carries the override lists (modifications, added and removed objects and components).
- **Humanoid clips sampled:** muscle curves evaluate only in Unity, so each (clip, rig)
  pair an Animator makes is sampled with `AnimationMode` on an instance in a preview
  scene: `frame_count = floor(length × frame_rate + 0.5) + 1` frames of local TRS per
  joint, in a `.tuxb`.
- **Meshes as imported:** the FBX importer's scale and axes are already in them; meshes
  built by Editor scripts and stored in `.asset` files or in the scene come the same way.
- **Every serialized field** of every component, as a typed dump (`fields`), beside
  typed `props` for the kinds the engine knows.
- **Nothing converted:** Unity's left-handed frame, quaternions `(x, y, z, w)`, degrees,
  UV origin and winding. Conversion is the importer's job (spec §11).

## Traps (each cost time once)

- **URP validates a material the first time an Editor session loads it** and Unity
  saves it at quit. The first export after a material was authored differs from the
  second, and the project's files change. The exporter warns (`Unity changed N material
  asset(s)`); `FixtureBuilder` writes materials already validated
  (`BaseShaderGUI.SetMaterialKeywords`). Imported materials (inside an FBX) are
  validated on every load and never saved: they are not in that warning.
- **Unity's working directory is the project**, so a relative output path lands inside
  it. The exporter refuses one.
- **Scene ids are unsigned, asset file ids are signed.** `GlobalObjectId` gives a scene
  object `"<targetObjectId>-<targetPrefabId>"` as `ulong`s; never compare with an
  asset's file id. `prefab.source` is the link between an instance's object and the
  asset's.
- **A mesh or material stored in a scene has no public id.** They are numbered from 1
  in first-reference order (spec §5.1).
- **Native assets and scenes report `AssetImporter`** through the API; the importer's
  real name is read from the `.meta`.
- **A prefab file's `PrefabInstance` record is a sub-object of type exactly
  `UnityEngine.Object`.** It is skipped, not dumped into `native`.
- **A prefab whose root is an FBX instance** is `asset_kind: "variant"` where it is
  instanced; its own root's instance is `"model"`.
- **`Time.fixedDeltaTime` reads `0.0199999921` for 0.02 in Unity 6** (time is stored as
  a rational). The export holds what the API returns.
- **`Transform` references name the GameObject**, in both the local and the asset form:
  a Transform has no entry of its own in the format.
- **`manifest.external` is sorted as text** (guid, then file id as a string), not by
  number.
- **A number token is checked, not only its value:** the validator keeps numbers as
  text and refuses `0.2588190730` (a trailing zero) or `1e-5` (the format writes
  `1E-05`), because byte-for-byte determinism depends on it.
- **A modification target with an unknown file id fails group `references`**
  (`dangling_reference`), before group `prefabs` can call it `dangling_target`: the
  validator stops at the first failing group. A test of a later group must leave the
  earlier ones green.
- **`package.json`'s `unity` field must match the API used** (the exporter needs
  Unity 6: `Rigidbody.linearDamping`), and a package's `dependencies` are copied into
  the project's `packages-lock.json` by the next Unity run: commit the fixture's lock.
- **A batch run of even the tiny fixture takes ~50 s** (Unity's start), and the first
  one after a package change recompiles. Budget minutes, run one at a time, and kill a
  run by PID only.
- **Unity writes `Library/`, `Logs/`, `UserSettings/` into the fixture.** They are
  ignored by `tools/unity/fixture/.gitignore`; add paths by name when committing.
- **Authoring a skinned mesh for the fixture:** `Mesh.SetBoneWeights` with the
  variable-count arrays drops every weight when one vertex has no influence. A mesh with an
  unweighted vertex is written with the `BoneWeight[]` setter (see `FixtureCases.cs`).
- **An imported material's `RenderType` tag** appears only after the render pipeline first
  loads it, so one session sees it and another does not: the exporter leaves the tags of
  a model's materials out (spec §9.1). Check a change to the material export with a fresh
  `Library/` and a warm one: `diff -r` of the two exports must be empty.
- **A missing prefab's placeholder has `GlobalObjectId` `0-0`:** the exporter names it by
  its `PrefabInstance` (spec §6.2).
- **No `Cargo.toml` under `tools/unity/`:** cargo scans the whole repository for git
  dependencies.

## Not done yet

- The importer (#173): everything in spec §11.
- Incremental export: every run writes everything.
- TextAssets, fonts and audio mixers (listed in `manifest.external`).
- A clip that no Animator plays on a rig is exported with its curves and no samples,
  unless `-trinoExportClipPairs` names its rig.
- Unity versions other than 6000.3.24f1, and a run on a full game project: the scale
  was measured on a synthetic scene of the same size.
