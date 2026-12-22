# ADR 0056: Unity import — an audited, deterministic conversion of the neutral export

Status: accepted (December 2026). Issue #173 (the first part: scenes, prefabs, models, materials,
colliders, props, report; skinned meshes, clips, controllers and audio are the second). Documentation
in `docs/unity/IMPORT.md`; the contract it reads is `docs/unity/EXPORT_FORMAT.md` (#172).

## Context

The exporter (#172) writes a neutral folder: canonical JSON and binaries, in Unity's frame. Something
has to turn it into Trino's own files, and the result has to be trustworthy without anyone checking a
whole game by eye. Three facts shaped the decisions: the engine's world is left-handed, Y up, in
metres, like Unity's, so position and scale copy; the engine's `sin` and `cos` are a polynomial (up to
about 1e-3 off), so its rotation matrix is not Unity's to the millimetre; and a prefab instance can
only override a few things.

## Decisions

### 1. The audit decides, not the importer's confidence

After a scene is built in memory, the engine's own `resolve` places every entity and each world
position is compared with the export's `world` matrix. The limit is 1 mm; one entity over it fails the
import and names the entity. The audit is a feature of the command, not a test: it runs on every
import, and `--plant <entity>=<mm>` proves it catches an error (nothing is written).

### 2. Where the engine's rotation is off, the importer corrects what it can and unpacks the rest

A plain entity gets the local position that, through the engine's *own* parent matrix, lands on
Unity's world position (reported as `compensated`). A part of a prefab instance cannot be corrected
one by one, so an instance that fails the audit is unpacked into plain entities and audited again.
Rotation, scale and the other columns are not changed: the report prints the largest difference.

### 3. A prefab instance stays one only when its overrides fit

`Override` carries a material (on a part that draws one model), visibility and simple props. A root
rename or move is the instance entity's own transform. Anything else (a child's transform, another
property, added or removed components or objects, a missing prefab asset) unpacks the instance, and
the report says which override did it. Overrides of an animator are dropped with a report line (the
animator is not imported yet). Nested instances inside a prefab are flattened.

### 4. Models are written in the engine's coordinates

The `.glb` master holds Unity's positions, normals and index order as they are. The bake's default
(`mirror_x = false`) copies glTF data into the left-handed world, which is what left-handed data
needs: no mirror, no winding flip, no round trip through a converter that mirrors. Only the texture
`v` is flipped (glTF's origin is the top). A mesh with several materials is split by the importer, one
child entity and one model per submesh, until the bake can do it (#177). The material's tiling and
offset are baked into the UVs, which is why a model's name can carry a hash of them.

### 5. Colliders map to what the engine has; the rest is aside, never lost

A box turned about Y only is an exact Yaw box (ADR 0035 §16 to §24). A tilted box is a 12-triangle
mesh collider (a `Ramp` is a wedge, never a slab). A convex mesh collider is `auto-hull`. A capsule on
X or Z, a rigidbody and a mesh trigger have no collider: they go to `<scene>.physics-extra.ron` (or
become the bounding box, reported). Nothing is dropped without a report line.

### 6. The project's classes are mapped by a rules file, never guessed

A RON file maps each class (or a `Namespace.*`) to `Props`, `Tag`, `Collider` or `Ignore`. A class
with no rule is listed in the report and `--strict` fails on it. Unity's own packages need no rule.
`Props` converts the serialized fields into the typed fields of ADR 0053; an object reference becomes
the entity's name path (relative inside a prefab).

### 7. Output is deterministic and incremental

No dates, no machine paths, sorted maps. When two assets would share a name, all of them take a hash
of their identity, so the result does not depend on the order the export is walked. The importer plans
every output as bytes, writes only what differs, and removes what its previous run made and this one
does not (`assets/unity-import/index.txt`). The manifest entries sit in a marked block at the end of
`assets/manifest.toml`; the rest is the project's, and a clash is an error.

## Consequences

- An import is as trustworthy as the 1 mm audit; a scene deep in rotated parents costs report lines
  (`compensated`, `unpacked`), not silent drift.
- The tilted-box mesh collider costs collision triangles; the report's budget shows them per scene.
- The second part (skinned meshes, clips, controllers, audio) reuses this plan, audit and report.
