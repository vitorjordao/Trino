# Trino's Unity exporter

A Unity Editor package that writes a whole Unity project (scenes, prefabs, models,
meshes, clips, controllers, materials, textures, audio, ScriptableObjects and the
project settings) into the neutral format of
[docs/unity/EXPORT_FORMAT.md](../../docs/unity/EXPORT_FORMAT.md) (`trino-unity-export`
version 2): canonical JSON plus content-addressed binaries, the same bytes on every run. It is
the first half of porting a Unity game (GitHub #172); the importer that turns an export
into Trino scenes, prefabs and assets is #173.

| Folder | What it is |
|---|---|
| `exporter/` | The package `com.trino.unity-export`: C# under `Editor/`, an Editor-only assembly, no dependency beyond Unity's own modules |
| `fixture/` | A minimal Unity 6000.3 URP project that covers the format (spec §12.1), built from text by `Assets/Editor/FixtureBuilder.cs`, `authoring/FixtureCases.cs` and the scripts in `authoring/` |
| `fixture-package/` | A local Unity package (`com.trino.fixture-art`, one 8×8 texture) that the fixture depends on by path, so a texture's asset path is not where its bytes are |
| `fixture-export/` | The fixture's export, checked in: what the validator's and the importer's tests read, so they need no Unity |

The whole tree is 3.2 MB (the exporter 0.3 MB, the fixture 1.8 MB, its export 1.2 MB in
83 files). There is no `Cargo.toml` under `tools/unity/` and Unity's `Library/`, `Temp/`,
`Logs/` and `UserSettings/` are ignored by `fixture/.gitignore`.

Every line of the exporter was written here over Unity's public Editor API
(`AssetDatabase`, `SerializedObject`, `PrefabUtility`, `AnimationUtility`,
`AnimationMode`, `Mesh`, the importers). It reads the declared type of a script's field
through .NET reflection on the project's own classes, and nothing of Unity's internals.

## Requirements

- Unity 6 (the package asks for 6000.0; it is written against Unity 6's API, for
  example `Rigidbody.linearDamping`). It was run and tested on **6000.3.24f1** with URP
  17.3 on Linux, and on no other version.
- Unity's own Animation, Audio, Image Conversion and Physics modules, which the package
  declares (installed by path, the Package Manager turns them on).
- Nothing else. The export needs no network and no licence beyond the Editor's.

## Install

Either add the package by path in the project's `Packages/manifest.json`:

```json
{
  "dependencies": {
    "com.trino.unity-export": "file:/abs/path/to/trino/tools/unity/exporter"
  }
}
```

(a path relative to `Packages/` works too: the fixture uses `file:../../exporter`), or
copy `exporter/` anywhere under the project's `Assets/`. Both give the same menu and the
same batch entry. Remove the line, or the folder, to uninstall.

## Export in batch mode

```
Unity -batchmode -projectPath /abs/path/to/Project \
      -executeMethod Trino.UnityExport.Exporter.Run \
      -trinoExportOut /abs/path/to/export \
      -quit -logFile /abs/path/to/export.log
```

Close the project in the Editor first: Unity opens a project once. With `-logFile -`
the log goes to the terminal.

| Option | Default | Meaning |
|---|---|---|
| `-trinoExportOut <dir>` | required | The folder to write. **An absolute path** (Unity changes the working directory to the project's). It must be empty, missing, or an earlier export: the exporter deletes an earlier export's files and nothing else, and refuses any other non-empty folder |
| `-trinoExportRoots <a,b>` | `Assets` | The project folders whose prefabs, models and ScriptableObjects are all exported. What they reference outside the roots comes along only when it is a mesh, a material, a texture or a sprite; the rest is listed in `manifest.external` |
| `-trinoExportScenes build\|all\|<a,b>` | `build` | The enabled scenes of the build settings, every scene under the roots, or a list of project paths (`Assets/Scenes/A.unity,Assets/Scenes/B.unity`). A path with no scene is an error |
| `-trinoExportOnly <text>` | none | Keeps only the scenes, prefabs, models and ScriptableObjects whose path contains the text (case-insensitive). What those reference is still exported. For trying one level before the whole game |
| `-trinoExportClipPairs <clip=rig,...>` | none | Samples a clip on a rig no Animator pairs it with. Each side is a project path or a GUID: the clip an `.anim`, the rig a prefab or a model. A pair that names nothing is an error |

Exit codes: **0** the export is whole and has no `error` diagnostic; **1** it failed (the
reason is the last `[TrinoExport]` line of the log) or holds an `error` diagnostic;
**2** `-trinoExportOut` is missing or relative. What the command line names (roots,
scenes, clip pairs) is checked before the folder is touched, so a typo leaves an earlier
export as it was.

The log's `[TrinoExport]` lines are the progress: the folder, one line per scene with
its object count, one every 100 asset documents and every 20 sampled clips, and the
total:

```
[TrinoExport] Exporting to /abs/path/to/export
[TrinoExport] 1 scene(s)
[TrinoExport] Scene 1/1 Assets/Scenes/FixtureScene.unity: 90 object(s)
[TrinoExport] Done in 0.5 s: 1 scene(s), 27 asset document(s), 8 binaries, 174 external, 0 error(s), 2 warning(s)
```

The exporter opens each scene alone, never saves a scene or an asset, and leaves an
empty scene open when it ends.

## Export from the Editor

**Tools › Trino › Export Project...** asks for a folder (empty, or an earlier export),
offers to save the open scenes, exports with the defaults above, restores the scenes
that were open and shows `manifest.json` in the file manager.

## Check an export

From the engine's checkout:

```
cargo xtask unity check-export /abs/path/to/export            # every group of spec §12.2
cargo xtask unity check-export <dir> --against <other-dir>    # + two exports are the same bytes
cargo xtask unity check-export <dir> --json                   # the report as JSON
```

It reads the export alone (no Unity), stops at the first group with errors, names the
failure, the file and the id, and exits 1. The reader and the checks are the
`trino-unity` crate (`crates/unity`), which the importer uses too.

An export repeats: the same project state gives the same bytes. To prove it on a
project, export twice into two folders and run `check-export a --against b`, or compare
a hash of the tree:

```
(cd <dir> && find . -type f | LC_ALL=C sort | xargs sha256sum | sha256sum)
```

## How long it takes

Measured on the scale test below (a scene of 10,177 objects with 1,500 nested prefab
instances and 3,174 procedural meshes of 2,380,500 vertices in all), Unity 6000.3.24f1
on Linux:

| | |
|---|---|
| The export itself | 8.8 s |
| The whole Unity run (start, import check, export, quit) | 41.5 s, 1.72 GB peak |
| The export on disk | 196 MB in 3,212 files (3,175 binaries) |
| `cargo xtask unity check-export` on it | 1.9 s, 155 MB peak |

The first run on a project Unity has not imported yet also pays the import
(`Library/`), which the exporter cannot shorten. There is no incremental export: every
run writes everything, which is what makes two runs comparable.

## Troubleshooting

- **`-trinoExportOut must be an absolute path`** (exit 2). Unity runs with the project
  as its working directory, so a relative path would land inside the project.
- **`... is not empty and is not an earlier export ... nothing was deleted`.** The
  folder holds something else. Give an empty folder: the exporter only ever deletes
  `manifest.json`, `project.json` and the format's own subfolders of an earlier export.
- **`no scene at '...'`, `'...' is not a folder of this project`, `'...' is not an
  animation clip of this project`** (exit 1). The command line names something the
  project does not have. Nothing was written and an earlier export is as it was.
- **Unity exits at once, the log says another instance has the project open.** Close
  the Editor, or the other batch run. One Unity per project.
- **The log ends before any `[TrinoExport]` line.** The package did not compile or the
  method was not found: search the log for `error CS` and for `executeMethod`. A
  project with compile errors of its own cannot run any `-executeMethod`.
- **`Unity changed N material asset(s) while loading them ... Export once more`.** The
  render pipeline validates a material the first time an Editor session loads it
  (keywords, render queue, disabled passes) and Unity saves what it changed when it
  quits. An export made in that session saw the materials before the fix; the next one
  sees them as saved, and from then on every export is the same. The message lists the
  files. Commit or review them (`git status` in the project), then export again.
- **A clip has `samples: []`.** No Animator in the exported scenes and prefabs plays it
  on a rig (it is used from code, or by an override controller alone). Name the pair
  with `-trinoExportClipPairs`.
- **`manifest.diagnostics`** lists what the exporter could not represent, each with a
  code, the asset or object, and a message: `missing_script`, `missing_reference`,
  `missing_scene` (a scene the Build Settings enable whose file is gone: skipped),
  `missing_managed_type`, `orphan_override`, `optimized_hierarchy`, `unweighted_vertex`,
  `unreadable_mesh`, `unreadable_texture`, `unreadable_asset`, `unsupported_property`,
  `non_affine_matrix`, `curve_path_not_in_rig`, `clip_not_sampled`, `rig_instance_differs`,
  `bad_synced_layer` (warnings), `platform_override` (an `info`) and `id_collision` (an
  error: the export fails). Spec §4.1 says what each means. A failure to write a file
  (a full disk, a permission) is not a diagnostic: it stops the export with exit code 1.
- **The export says which build target it was made on** (`manifest.build_target`): the
  texture sizes and formats and the audio frequencies it holds are those the Editor
  imported for that target. Export from the target you port from, or read only the
  source sizes (spec §9.2).
- **A script, a shader, a font, a text asset or an audio mixer is not in the export.**
  By design: they are listed in `manifest.external` with their GUID, file id, type and
  path, and a reference to one keeps those. Spec §2 has the whole rule.

## The fixture

`fixture/` is a Unity project of a few hundred kilobytes. Nothing in it was downloaded:

| What | Made by |
|---|---|
| `Assets/Models/*.fbx` (an asymmetric letter F with two submeshes and a generic clip; a Humanoid of 37 bones with a skinned mesh and a walk; three cubes under an empty root) | `blender -b --python tools/unity/fixture/authoring/generate_fbx.py` (Blender 5.2; `-- cluster` writes only the three cubes) |
| `Assets/Textures/*`, `Assets/Audio/Beep.ogg`, `fixture-package/Textures/PackagePixel.png` (a 32×16 PNG, a 16×16 JPEG, a 0.2 s beep; for version 2 a 64×32 sprite sheet, a 16×16 TGA, a 16×8 float EXR, the package's 8×8 PNG) | `python3 tools/unity/fixture/authoring/generate_media.py` (needs `ffmpeg` for the JPEG and the Ogg; `generate_media.py v2` writes only the version 2 files, so the others stay byte for byte) |
| The first scene, prefabs, materials, clips, controllers, ScriptableObjects, the URP assets and the import settings | `Assets/Editor/FixtureBuilder.cs` |
| The version 2 cases: `Assets/Scenes/CasesScene.unity` and `Assets/Cases/` (spec §12.1) | `authoring/FixtureCases.cs`, run by `authoring/build_cases.sh` |
| `Assets/Scripts/*.cs`, `Assets/Shaders/SimpleCustom.shader` | Written by hand |

The project is checked in as built. To export it again (what wrote `fixture-export/`),
from the repository's root:

```
mkdir -p target/unity-logs
~/Unity/Hub/Editor/6000.3.24f1/Editor/Unity -batchmode \
    -projectPath "$PWD/tools/unity/fixture" \
    -executeMethod Trino.UnityExport.Exporter.Run \
    -trinoExportOut "$PWD/tools/unity/fixture-export" \
    -quit -logFile "$PWD/target/unity-logs/fixture-export.log"
```

Then export once more into another folder and compare, and run the tests that read the
export's facts:

```
... -trinoExportOut "$PWD/target/unity-export/second" ...
cargo xtask unity check-export tools/unity/fixture-export --against target/unity-export/second
cargo test -p xtask --test unity_export
```

A change of the exporter that changes no byte of `fixture-export/` needs no commit
there; one that does is reviewed as a diff of text, like a golden.

To rebuild the cases of version 2 (`FixtureCases.cs` copies itself into `Assets/Editor` for
the run and removes the copy; it deletes and writes `Assets/Cases` and `CasesScene.unity`
again, and leaves the first scene and its ids alone):

```
bash tools/unity/fixture/authoring/build_cases.sh
```

To rebuild the first scene (after changing `FixtureBuilder.cs` or an authoring
script):

```
~/Unity/Hub/Editor/6000.3.24f1/Editor/Unity -batchmode -projectPath "$PWD/tools/unity/fixture" \
    -executeMethod Trino.Fixture.Editor.FixtureBuilder.BuildAll -quit -logFile -
```

Either rebuild gives the scene and the prefabs new file ids, so the export and the ids the
tests quote change with it: export again and update `xtask/tests/unity_export.rs`. Run only
one Unity at a time, and only on the fixture: a second instance on the same machine slows
both, and the first import of a fresh `Library/` takes about a minute. The export is the
same with a fresh `Library/` and with a warm one (`diff -r` of the two is empty).

### Scale test

`fixture/authoring/StressBuilder.cs` builds the scene the numbers above were measured
on. It lives outside `Assets/` so the fixture stays small:

```
cp tools/unity/fixture/authoring/StressBuilder.cs tools/unity/fixture/Assets/Editor/
Unity -batchmode -projectPath "$PWD/tools/unity/fixture" \
      -executeMethod Trino.Fixture.Editor.StressBuilder.Build -quit -logFile -
Unity -batchmode -projectPath "$PWD/tools/unity/fixture" \
      -executeMethod Trino.UnityExport.Exporter.Run -trinoExportOut "$PWD/target/unity-export/stress" \
      -trinoExportRoots Assets/Stress -trinoExportScenes Assets/Stress/Stress.unity -quit -logFile -
cargo xtask unity check-export target/unity-export/stress
rm -r tools/unity/fixture/Assets/Stress* tools/unity/fixture/Assets/Editor/StressBuilder.cs*
```

The last line matters: the stress assets are 200 MB and must not be committed.
