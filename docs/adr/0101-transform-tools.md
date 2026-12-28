# ADR 0101: the editor's transform tools

Status: accepted (December 2026). Issue #332. No file format of a game changes; a project may have
one new file, `assets/editor.ron`.

## Context

The Scene view had one way to move, turn and stretch: along the world's axes, about the active
entity, by fixed steps counted from where the drag began. A selection followed the active entity's
move, but not its turn nor its stretch. Placing a level by hand needs the rest: local axes, a common
pivot, a grid, one model's corner on another's, things standing on slopes. Handles for colliders
and lights (#331) and for path points (#338) come next and need the same parts.

## Decisions

### 1. Two choices: the axes and the pivot

- **World or local** (X). Local axes are the active entity's: its rotation under all above it, unit
  vectors square to one another whatever the scales. Under a mirrored parent they are mirrored too, so
  each points where the entity's own does.
- **The Scale tool is always local.** A scale is three numbers along the entity's own axes; along the
  world's, one handle of a crate turned 45 degrees would change two of them and leave out a shear (§3).
  Before this tool the handles were drawn along the world and changed the entity's own number: now they
  are drawn along what they change.
- **The active entity's origin or the center** (Z): the middle of the box around everything the
  selection draws, children included; an entity that draws nothing counts as a point.
- A drag keeps the axes and the pivot it began with.
- What the mouse holds goes with it. The rings used to turn against the mouse: their sign was a
  right-handed world's, and this one is left-handed. A ring's angle is measured on its own plane, where
  the mouse's ray meets it, so the point held stays under the mouse on a slanted ring too, and which side
  of it shows needs no rule. (The first version asked the view's direction for that; for an entity away
  from the middle of the picture it is the way from the eye to the entity that counts.) Seen edge on, by
  less than about 12 degrees, a ring is two lines some pixels apart, its near half and its far one, and
  the mouse pulls along the screen the half it is on. They go opposite ways as the ring turns, so
  holding always the near one turned the entity against a mouse on the other.
- **A drag belongs to the entities it took.** It ends when they are no longer where it left them: deleted,
  reordered, undone or reloaded, another selection, another scene. Esc puts back everything it did and
  leaves no undo step; Ctrl+Z with the button down undoes it, and a redo brings it back. It ends too, with
  what it did so far, when a parent of an entity moves, when the view was not drawn in the frame before
  (another tab came in front of it), and when another window takes the focus: where the button is let go
  then, nobody may say so. The scene's file written by another program during a drag is not loaded over
  what the drag moved, as with any unsaved edit; when nothing moved yet it is, and the drag goes on only
  with an entity that is still as it took it.
- **A drag is its own tool's to the end** (since ADR 0102): another tool's key with the button down is for the
  next drag. The button up ends it whatever the tool is.
- **In a view along an axis of the world the middle of the Move tool leaves that axis alone**, to the bit, with
  the grid on too (since ADR 0102): the sums from an eye 2 km away left some tenths of a millimetre there.

### 2. Steps belong to the project, then to the session

`assets/editor.ron` holds the project's: `(version: 1, snap: (move: 0.5, angle: 45.0, scale: 0.1,
grid: true))`, what it leaves out being the engine's (0.25 m, 15 degrees, 0.05). It is a file of its own
because `trino.toml` refuses fields it does not know, so an older engine would not open a project that
has them; and nothing bakes it. A session's own steps live in memory until they are saved for the project.

- **Relative** (the default): a whole number of steps from where the drag began.
- **On the grid**: multiples of the step from the world's origin, measured along the axes dragged. The
  **active entity's position** lands on it, whichever the pivot is, and the others keep their places
  around it. Along local axes that is the world's grid turned to them.
- A scale lands on multiples of the step in the active entity's own number, where one of its axes lies
  along the handle. The others take the same factor.

All of it is `tools::snap::Snap` (`position`, `length`, `angle`, `scale`), which knows nothing of
entities or gizmos. `tools::handle::PointDrag` is the other shared part: a point held under the mouse,
along a line or on a plane. A radius is `snap.length` of one, a path point `snap.position`.

### 3. A selection moves as one body, as far as a transform can say it

Positions are exact under every parent: turned, scaled, mirrored. For the rest:

- **A turn writes positions and rotations, never a scale.** Under a parent scaled unevenly the shape of
  an entity in the world changes as it turns. That is what typing the angle in the Inspector does; the
  other choice was to write a scale to make up for it, which is still wrong at most angles and leaves
  numbers nobody typed.
- **A stretch writes positions and scales, never a rotation.** Across an entity's own axes the true
  result is a shear, which position, rotation and scale cannot hold. Each of the entity's axes takes the
  length the stretch gives that direction, and the shear is left out. So it is exact when it is the
  same on every axis, and when it runs along the entity's axes (its own local axes always do, even under
  a parent that shears it), and close otherwise.

  Refusing the drag was the alternative: then a selection with one crate at 45 degrees could not be
  stretched at all. Splitting the shear into a rotation and a scale (a polar decomposition) turns things
  that nobody turned.
- **A scale keeps its sign and stays at 0.001 or more.** The old tool took a mirrored entity to 0.001 at
  the first pixel.
- **A child selected with its parent follows it** and is not changed itself, or it would move twice.
- What a drag does not change keeps its bits, and a drag back to its start gives the file's text back:
  there it writes the numbers it began with, not a step nor what the sums leave. (With surface snap the
  selection rests on what is under the mouse, at the start too.)
  Every rotation goes through `Transform::set_rot` (ADR 0096).

### 4. Vertices and surfaces

- **Vertex snap** (a toggle, or V held): the Move tool takes the selection's vertex under the mouse and
  puts it exactly on a vertex of anything else, whatever the steps say. Of vertices under the same
  pixels the one in front is meant, and one behind something the view draws opaque is not, but in the
  wireframe, where it is seen. A collider with no model hides nothing (in the colliders-only view it is
  what is drawn, and hides), nor does what lets the light through: a tint, a vertex color or a texture
  with alpha, additive and multiplied draws, water; of a model with several materials, each its own.
  (The selection's own vertex can be a hidden one: it is only taken.)
- **Surface snap** (a toggle, or Ctrl + Shift held): the Move tool's new middle handle slides the
  selection over whatever is under the mouse, floors, walls and ceilings alike. The selection **touches**
  the surface with its outermost vertex and is all on the outer side, with the pivot over the mouse.
  Aligned, it is first turned the shortest way that takes the active entity's up to the normal. With
  steps on, it takes them along the surface's two most level world axes and stays on it.
- A model is its triangles at rest, from the side that shows; an entity without one is its collider. A
  trigger is neither. With nothing under the mouse it is the ground at y = 0, and over the sky the
  selection stays where it was.

**Cost.** Nothing is worked out until a drag asks. Then one box per entity is gathered, once, and each
place of the mouse holds its ray against the boxes and reads the triangles of those it goes through,
nearest first, until none can be nearer. Meshes are decoded when first needed and dropped with the
drag; a box around each 32 of their triangles lets a ray skip them.

Vertices have limits, for from low down a ray goes through a thousand boxes. Of one thing at most 16
places are looked for behind the surfaces (a hard corner is one place, however many vertices it has): the
8 nearest the mouse, then the 8 nearest the eye. A place of the mouse looks for at most 128 in all, things
nearest first, and once it has a vertex it reads at most 32,768 more. So in a crowd it can miss a vertex
that is nearer the mouse, but what it leaves out of a thing is always farther from the eye than 8 places
of it that it looked for.

On 10,000 entities of 2,000 models of 1,200 triangles, in a development build (`opt-level = 1`)
on a machine busy with other builds (`big_scene_drag_times`, an ignored test in `tools/tests.rs`; the quietest of 12 runs):

| The view | A place of the mouse over surfaces | Over vertices |
|---|---|---|
| From above | 0.12 ms on average, 0.2 at worst | 0.44 ms, 0.7 at worst |
| From low down, along the rows | 0.18 ms, 1.0 at worst | 2.0 ms, 5.0 at worst |

The first place, which gathers the boxes, took 2 to 3 ms. So there is no tree over the entities' boxes: it
would have to be built at the start of the drag to save a part of a millisecond.

### 5. View modes

**Wireframe** is drawn by the editor into the renderer's picture: the renderer has filled triangles
only, a line mode is a GPU feature that not every adapter has, and no game needs it. **Colliders only**
leaves the models out, picks by colliders and lands on colliders.

## Consequences

- `crates/editor/src/tools/` holds all of it; the viewport calls `Tools` in a few places. The maths are
  functions of a `Scene` with no window.
- #331 and #338 bring their handles: where they are, what they write, and one undo step each.
- Skinned models are met in their rest pose, not in the pose shown.
