# ADR 0096: an exact rotation beside the angles

Status: accepted (December 2026). Issue #327. Scenes v12, prefabs v10; TSCN unchanged.

## Context

A transform stores its rotation as Euler angles in degrees. Content from another tool carries a
quaternion, and the way to angles and back does not return its bits: a game that hashes its state,
replays input or compares with recorded data needs the rotation it was given. Near 90 degrees of yaw
the angles are ambiguous as well. And `resolve` turns angles into a matrix with the raster's fast sine
and cosine, whose error grows with the distance from the parent.

## Decisions

### 1. `quat: (x, y, z, w)`, optional, after `rot`

```ron
transform: (pos: (0.0, 1.0, 0.0), rot: (0.0, 90.0, 0.0),
            quat: (0.0, 0.70710677, 0.0, 0.7071068), scale: (1.0, 1.0, 1.0)),
```

- **When it is there it is the rotation**, and `rot` is what people read. Its bits are the file's:
  nothing normalizes it, and a save that did not touch the entity keeps its text. Code that needs
  them reads `quat`: `Transform::rotation()` is scaled to length 1.
- The matrix comes from the quaternion scaled to length 1 (in 64 bits), so one of another length
  turns and does not scale. No sine nor cosine is taken.
- One that is no rotation (zero, not finite) is an error of `scene check`, wherever it is: a hidden
  entity, what an instance gives a part, a prefab nobody placed. What shows the scene anyway goes by
  the angles.
- `f32`s in RON are written with the digits that give them back: positions and scales were exact
  already. A test holds every kind of `f32` to that, signed zeros and subnormals included.

### 2. Editing the angles rewrites the quaternion

The other choice was to drop it. Then the first touch would turn an exact entity into one that is not,
and a project that reads quaternions would have to convert the angles itself, each in its own way.

- **One function does it**, `Quat::from_euler_degrees` in `trino-core`: the same bits on every target,
  for the editor, an importer or a project's bake. It uses the core's accurate sine and cosine.
- `Transform::set_rot` is how code turns an entity. Angles equal to those it has change nothing, so a
  drag that comes back to where it began keeps the original bits. The Inspector does the same across
  the frames of an edit: 90 typed over as 9 and then 90 again is the rotation that was there.
- A drag of the gizmo turns from the rotation that is **drawn** (`Transform::angles`), also when `rot`
  says another.
- An entity **without** a quaternion gets none: a project that never had them sees no new field.
- "Reset" in the Inspector gives an entity that had one the identity.

### 3. In an instance's override, the two are one

`rot` alone turns the part to the angles, whatever the prefab has; with `quat` too, both replace the
part's; with `quat` alone the angles are worked out from it.

### 4. Two rotations in one transform are a warning

Somebody who edits `rot` in the text and leaves `quat` turned nothing. `scene check` says so, for
hidden entities and overrides too, when they are more than **0.1 degrees** apart: a hundred times the
rounding of angles written as `f32`, and less than anyone types on purpose. The exit code stays 0, since the
file has one meaning.

### 5. A file says the lowest version that holds it

The version has to change: an older engine would ignore `quat`, turn the entity to the rounded angles
and drop the field on its next save. But a scene without one has to be written as it was. So the version is a
ladder, as the TSCN's is (ADR 0053 §5): `Scene::file_version` is 11 without a quaternion and 12 with
one, `Prefab::file_version` 9 and 10. In memory every scene is `SCENE_VERSION`. Files of older versions
are still brought to v11 (v9) when they are saved.

### 6. The scene as written, for a project's own bake

`trino_scene::authored(&scene, &library)` returns every entity in the file's order, **hidden ones and
what is under them included**, each with its name path, its parent, whether it is shown, and the entity itself:
its exact local transform and every component. Prefab instances are replaced by their parts with the
overrides applied. `resolve` cannot serve for this: it keeps world matrices, drops what is hidden and
applies a platform's variants.

### 7. Reading a file is linear

`Scene::from_ron` read the version first by parsing the whole file into a struct with that one field, and `ron`
passes over the numbers of unknown fields in a time that grows with the square of the text. The
version is the first field, and is now read alone, past any comments and `#![enable(..)]` before it.

## Measured

- A part 1 km from a turned parent, 200 rotations: 0.2 mm off at worst with the quaternion, 2.07 m with
  the angles (`a_part_far_from_its_parent_is_nearer_its_place_with_the_quaternion` prints both).
- A generated scene, development build, x86-64: 2,000 entities took 4.9 s to read and take 16 ms;
  10,000 take 74 ms, and 0.4 s to save over the file with one entity changed.

## Not done

- 2D sprites turn by `rot.z`, as before.
- `unity import` writes angles only (#173 could add the quaternion).
- The sine and cosine of the angles' path are the ones they were (#314).
