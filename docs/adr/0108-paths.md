# ADR 0108: paths, straight or smooth

Status: accepted (December 2026). Issue #338. No scene or baked format changes; `assets/props.schema.ron`
takes two more options on a `gizmo: Path`, and a file without them reads and is written as before.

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
- **A point written twice is a corner.** The curve comes to it heading straight from the point before and leaves
  straight for the next one, with a segment of length zero between. It is how one path has a sharp turn among
  smooth ones, with no field for it, and a test holds it. (It was first written here that the two are one place;
  they are not.)
- Points are less than 1e18 m from each other. The square of much more is past what an `f32` holds, and the curve
  and the lengths are then not numbers; a check on each call would cost every path for one that nobody makes.

### 3. A distance is measured, not looked up

A smooth segment is measured by quadrature in four pieces, and the place of a distance is found by halving the
piece it ends in: a ten-thousandth of the path at worst in the tests, against a walk of a thousand steps
per segment. A table of samples would need memory a baked scene does not have and a build step for paths
that code makes. The cost is written on the module: what moves every frame on a console keeps its
segment and `t`, or the lengths of the segments.

### 4. Closed and smooth are options of the gizmo

```ron
(key: "stops", default: Vec3s([]), gizmo: Path(closed: "loop", smooth: true)),
(key: "loop", default: Bool(false)),
```

- **`true`, `false` or the key of a `Bool` field of the block.** ADR 0102 writes what is the same for every
  entity in the schema and names a field for what differs. Whether a path is closed is either: all of a
  game's rails may be loops, while its patrols are some of each. So these two take both forms.
- **A block without the field says no**, whatever the schema's default is: the game reads nothing there. Of a key
  written twice the first counts, as for every other key of a block.
- They are errors on a gizmo that is not a `Path`, and so is a key that is not a `Bool` field of the kind.
- The schema is not baked. A game reads its own `Bool` and gives it to `Path::new`; a test bakes a scene,
  walks the path as a game does and finds the lines the Scene view draws. (An entity turned by angles alone,
  without `quat`, has a matrix up to a thousandth off unit length, ADR 0035 §17: 4 mm at 4 m from it.)

### 5. The editor places the points, then samples

The curve through stretched points is not the stretched curve. The editor puts the points in the world and
samples there, so the lines, the lengths and a game that places its points first agree. The Inspector shows the
length and each segment's under the points, in the world's metres, for a part of a prefab instance too.

It measures at the entity's place, with `scaled: true` or not. Without it a path keeps its metres along each axis
of its entity, but the axes of one that is turned under a stretched parent are not square to each other: 3 m and
4 m at a right angle in the file are 6.28 m across there, and not 5. A hidden entity is not in the view, and its
place is worked out from its parents.

### 6. The Shape tool changes its points

A path has a dot on each of its points (ADR 0102): of every block that has one, around that block's own
offset, and of what an instance's overrides give its parts. Each of these is one undo step.

- **A drag moves a point** as it moves any center: by steps or onto the grid, onto a vertex or a surface, held
  to the field's `min` and `max`. The other points keep their bits, and Esc gives back the file's.
- **Shift and a press on the line puts a point in**, after the one its segment begins at. A click leaves it
  there; with the button down it goes with the mouse. It begins on the line, whatever the step: a step is how
  far a drag goes. The grid is a place, so with it on the new point is on it at once, in the ways its
  segment goes, unless that is where one of the segment's ends is, give or take a hundredth of a step (an end
  that was computed is not on the grid to the last digit).
- **Ctrl + click on a point takes it out**, and so does **Delete** with the mouse on it. A drag with Ctrl is still a
  drag, of the dot it began on, with the magnet the other way round. While Delete is held its key repeats go to
  nobody: the next one would delete the entity. After either of the two, Delete pressed again does nothing, until the
  mouse leaves the place (8 pixels, what grabs a dot: a hand on the keyboard moves it a little) or clicks.
- With Shift or Ctrl held, the view says what a click would do, and shows the new point where it would be.
  A dot under the mouse comes before the line that goes through it.
- **A path's point comes before a center at the same place**, the collider's offset or a `Point`. A path mostly
  begins where its entity is, and so does a collider with no offset. The center has its number in the Inspector, and
  its dot back once the point is elsewhere. Ctrl + click and Delete go further: they are for the path's point
  that the mouse is on, also when another dot is some pixels nearer or held, and so never for the entity there.
  Of two paths' points at one place it is the first block's.
- What is written is the field's whole list, in the block or the override it was read from.

**Whose keys these are.** Ctrl + click takes a point out in Unity's 2D colliders and in Blender's Curve Pen. To
add one, Unity's edge collider asked for Shift until 2019 and now takes a plain click in a mode of its own; a
plain click here selects what is behind the line, so it is Shift. **Delete** goes by the mouse because no point is
selected: were it the entity's there too, a key meant for a point would take all of it.

A dot in the middle of each segment to drag a new point out of was the alternative. It doubles the dots of a path,
and it puts the point in the middle, where few are wanted.

The place under the mouse is looked for on the lines the view draws and then on the curve itself, on the
screen: half way there is not half way in the world. (`Path::segment` works a cubic out once for all of its
places.) A point put in on a smooth segment is on the curve, which then goes through one point more and changes a
little near it.

## Not done

- A path with fewer than two points has no line to add to: the first ones come from the Inspector. Nor is a path
  made longer by a click past its end: add a point to the last segment and drag the last one.
- Several points moved or deleted at once.
- A segment with one end behind the camera is not drawn, and takes no point until the view shows it.
- A direction to look or a bank at each point: a second list of the entity's data.
