# ADR 0102: handles for colliders, schema gizmos and lights

Status: accepted (December 2026). Issue #331. No scene or prefab changes; `assets/props.schema.ron` takes
options on a `gizmo`, and a file without them reads and is written as before.

## Context

A collider's size, a light's reach and a prop with a gizmo were drawn in the Scene view and changed in the
Inspector: fitting a trigger to a doorway was typing six numbers and looking. ADR 0092 left the dragging
out. ADR 0101 made the parts a handle needs: a point held under the mouse, steps, and what it lands on.

## Decisions

### 1. A tool of its own

**The Shape tool (T)**, beside Move, Rotate and Scale. With it the active entity has dots on what its
numbers draw, and no arrows.

Showing the dots together with the Move tool's arrows was the alternative. A collider is often as large as
its model and around the same origin, so its dots lie on the arrows, and which of the two a press takes would
depend on some pixels. A tool also makes "costs nothing" easy to say: with another one nothing is
worked out, and the tests count it.

A dot moves a number, never the entity, and a click on one selects nothing: nor does a drag from one start a
box select, also where the dot goes nowhere (§3).

### 2. A dot for each number the file has

- **Colliders.** A box and a ramp have six faces, a sphere six ends of its radius, a capsule its two caps
  (the height) and four sides (the radius); all have the center, which is the offset. `Auto` and `Mesh`
  have a size the file does not say, the model's: only the center.
- **Schema gizmos.** `Sphere` and `Box` have the same dots, `Point` is one. The center is there when the
  schema names an offset field *and* the entity has it, in the same block. Each block of an entity
  (ADR 0097) has its own dots, two of a kind too. Of a key written twice in a block only the first has dots:
  it is the one that is read. A `Path` has one on each point; its points are
  added and removed too (ADR 0108 §6).
- **Lights.** A point light has six ends of its reach. A spot has one, and four on each cone, the inner
  ones between the outer, since both may have the same angle.
- **The sun**, when nothing is selected, which is when the Inspector shows the scene: one dot, always
  120 pixels from what the view looks at, on the side the light comes from. A prefab has no sun.
- **A prefab instance** has dots for what its overrides say, on the part they say it of. The prefab's own
  numbers are not the scene's to change: a dot that added an override by being touched would be a choice
  nobody saw. Give the part an override in the Inspector and its dots appear. Of two overrides that say the
  same thing the last has the dots, as it is the one that counts.
- **A platform variant's scale moves no dot** of a collider, the entity's own or a part's: colliders do not
  have it.

### 3. What a drag does

- **A face goes and the one across from it stays**, so the size and the offset both change. **Shift** takes
  both faces and leaves the center. A schema box without an offset has no center to move: always both. Where
  the offset's limit stops the center, the size stops with it, or the face across would be the one to go.
- **The numbers are the file's, the steps are the world's.** Under a scale of 2, a step of 0.25 m
  changes a collider's size by 0.125. What comes out is rounded to a hundredth of a millimetre in the
  world, so no drag writes `1.2345678`; what a drag does not move keeps its bits, and one that comes
  back to its start gives the file's text back.
- **Everything of `Snap` applies** (ADR 0101): faces and centers go by steps or land on the grid, a radius
  and a reach are whole steps long, cones and the sun take the angle's step. With the vertex or the
  surface snap a dot lands exactly there, without steps; a cone and the sun, which are only angles, do not.
- **Limits are the Inspector's**: a collider's fields, a light's, the schema's `min` and `max`. A capsule is
  never shorter than its two caps, an inner cone never wider than the outer. A size with no `min` stops at
  zero. A number that is past its limit already is dragged from where it is, not from the limit.
- **Odd numbers are dragged from what they draw**: a negative radius or size, a capsule shorter than its
  caps (a ball). What the drag does not change stays as odd as it was, and Esc gives it all back.
- **A dot whose line is seen end on is faint and goes nowhere** (under 9 degrees: a pixel would be metres). In a
  view along an axis two such dots lie over the center or some pixels from it, so a press there takes the
  offset: a dot that can go comes before one that cannot. The center goes over the plane of the screen; in a
  view along an axis of the world that plane is square to the axis, and the number along it keeps its bits.
- **A path's point comes before a center at its place** (ADR 0108 §6).
- **Of dots at one place the way the mouse goes says which** (within 2 pixels: a size of zero, a small thing from
  far away): the one that goes that way, within 32 degrees, else the center. Dots of two things at exactly one
  place are not told apart like this when they go the same way: the first has it.
- **One path back**: `ViewAction::SetShape` carries whole values (a collider, a light, the fields of a
  block that the dot changes, the sun). One drag is one undo step, like any gesture.
- **A drag ends** as the others do (ADR 0101 §1): Esc puts the numbers back; it does not outlive the
  selection, the scene, the view, the window's focus, the entity's place, nor a number changed by
  something else. After any of these Esc writes nothing. A tool's key with the button down changes the tool,
  and the drag stays its own tool's until the button is up.

### 4. Options of a schema's gizmo

```ron
(key: "size", default: Vec3((2.0, 2.0, 2.0)), min: 0.0,
 gizmo: Box(offset: "center", scaled: true, color: (255, 120, 60), arrow: true, label: "Pushes")),
(key: "center", default: Vec3((0.0, 1.0, 0.0))),
```

- **What is the same for every entity is in the schema** (`scaled`, `color`, `arrow`, `label`). **What
  differs is another field of the block, named by its key** (`offset`). A second kind of value, "a number or
  the name of a field", was not needed for any of these.
- `scaled` is off by default: a gizmo is in metres, as since ADR 0092. On, it takes the entity's scale, as a
  collider does.
- `arrow`: along a `Path`, to a `Point`, and out of a `Sphere` or a `Box` along the entity's +Z.
- `gizmo: Box` stays valid and is what a gizmo without options is written as. An unknown option is an
  error, as an unknown key is; so is an `offset` that is not another `Vec3` field of the kind. An engine from
  before this refuses a schema that uses options, with the line; one that does not is the same file for both.

## Consequences

- `tools/volume.rs` (a box, a ball, a capsule or a place in a space, and what a dot does to it) knows nothing
  of scenes; `tools/knobs.rs` has the tool; `tools/prop_gizmo.rs` draws and measures a schema's gizmo, for the
  view and for the tool alike.
- The sun's azimuth and elevation have one pair of functions, shared with the Inspector.
- What a frame costs does not grow with the scene: the selection's items are found by a binary search in
  the resolved list, which is in the scene's order.
- Only the active entity of a selection has dots. Changing twenty colliders at once is the Inspector's
  (#330).
