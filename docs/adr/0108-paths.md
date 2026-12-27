# ADR 0108: paths, straight or smooth

Status: accepted (December 2026). Issue #338. No scene or baked format changes.

## Context

A `Vec3s` field with the `Path` gizmo was a row of numbers in the Inspector and a polyline in the Scene
view. What walks along it was each game's own code, so the line the editor drew and the way a patrol
took were two things that could differ, and a curve could not be seen at all.

## Decisions

### 1. One sampler, in `trino-core`

`trino_core::path::Path` borrows its points, from a `const` or from an entity's data in a baked scene
(`Props::get_list`), and answers where it is by segment and `t` or by the distance along it, where it is
heading, and how long it is. The editor draws and measures with it, and a game asks the same functions.
Only `+ - * /`, comparisons and the core's `sqrt`: the same bits on every target, no allocation.

### 2. The smooth curve is a centripetal Catmull-Rom spline

- **It goes through its points.** A level is placed by points where something has to pass. A Bézier or
  B-spline is pulled toward them, and handles are more to edit than a row of points can hold.
- **Centripetal and not uniform.** The uniform one, the shortest to write, loops back and overshoots
  between two points that are close to each other, which is what a path drawn by hand is full of.
  A test holds the curve to going forward there.
- **Moving a point changes the two segments on each side of it** and nothing else of the path.
- An open path begins and ends as if it went on straight. A closed one has no seam.
- Two points on one place are a segment of length zero, not a division by it.

### 3. A distance is measured, not looked up

A smooth segment is measured by quadrature in four pieces, and the place of a distance is found by halving the
piece it ends in: a ten-thousandth of the path at worst in the tests, against a walk of a thousand steps
per segment. A table of samples would need memory a baked scene does not have and a build step for paths
that code makes. The cost is written on the module: what moves every frame on a console keeps its
segment and `t`, or the lengths of the segments.

## Not done

- A direction to look or a bank at each point: a second list of the entity's data.
