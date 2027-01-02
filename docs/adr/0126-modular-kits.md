# ADR 0126: Modular kits — sockets as markers, checks over the baked meshes

Status: accepted (January 2027). Issue #370. Format: `kits/<name>.kit.ron` (`trino_scene::kit`,
no binary format of its own).

## Context

A level built from modular parts fails in ways that only show on screen: a wall whose end does
not match its neighbor, a pivot off its corner, two faces in one plane that z-fight on the N64's
16-bit depth, a foundation that stops above a slope. The parts are made by people and agents, so
each of these has to be a check with a message naming the part, and assembling has to work both
in the editor and as text.

## Decisions

### 1. A kit is a text file over prefabs; parts stay ordinary models

`kits/<name>.kit.ron` names the footprint of a cell, the build grid (`snap`), the depth a
foundation reaches, the parts (name, kind, variant prefabs, size in cells), which sockets join,
and the runs. Parts are prefabs, so materials, colliders, LOD and per-console variants are what
they already are. Nothing of a kit reaches a console: a scene holds ordinary instances (or a run
entity the resolve expands on the host), so the consoles' image, frame and formats are unchanged.
A kit whose consoles draw something else (the old street's light houses, ADR 0118) says
`platforms: ["pc", "web"]`: `kit check` judges and budgets those builds only. Two original kits
ship: `kits/old_town.kit.ron` meets the 12-to-20-part bar (18 parts, assembled in
`scenes/old_town_kit.scene.ron`), while the showcase street (#361) uses `kits/old_street.kit.ron`
(25 parts: stone and timber storeys, the roof with its edges, chimney, stair, kerb and piers),
which also passes `kit check`.

### 2. Sockets are glTF empties `snap.<type>`, read as markers

The bake already keeps leaf empties as `MRKR` markers (ADR 0057), so no format changes. A
socket's type is its name (`snap.side`, `snap.side.001`), its facing the marker's local +Z in
glTF (Blender's -Y). Side sockets mate turning the part so they face each other; `top` meets
`bottom` without turning. Which pairs may meet is the kit's `joins`, by part name or kind. A part
whose two ends differ (a roof's verge to the left or to the right) names its sockets by two types
(`snap.left`, `snap.right`): one type for both would let the ends be swapped. A part declared
`end_piece: true` has one of the two sockets only, and that is not said as missing; any other
part that lacks one is an error.

### 3. The checks are pure functions over the baked TMDL, per platform

`kit::check::check(kit, library, targets, meshes)` takes the baked bytes from the caller, so it
checks what a console draws, not the glTF, and needs no file access. Per variant: the box against
the footprint (origin = middle of the floor), sockets on the socket grid, a foundation's depth,
its own coplanar faces, and a socket no join names (a warning). A side of a join names every
part of that name or kind. Per join: the two parts are placed socket on socket, compared
as far out as the larger of their footprints and overhang reaches (a part of two cells has a border
past one cell), and (a) the
border each leaves in the shared plane (open edges, and the edges where a face lying in the plane
meets one that does not, so a closed end has its outline too) must have the same profile
(Hausdorff distance, 1 cm). Where neither leaves a border, the two must still meet along the
socket's facing: a mount on a face (a balcony on a wall, both sockets inside the wall) passes,
and any room between them is said,
(b) no two faces of the two may lie within 1 cm of one plane, face the same way and overlap.
Mutation tests move a vertex, move an origin, shorten a foundation and add a coplanar face, and
each must fail naming the part.

A platform whose variants draw the same geometry as one already judged is not judged again. The
report lists triangles, draws, materials and textures per variant and platform.

Two of the kit's art fields are checked, on the PC's pictures:

- `texel_density`: each textured submesh of a part gets that many pixels per meter (its
  area-weighted median, ADR 0120) within `[art] tolerance`, else a warning, as `scene check`
  says it. A console's pictures are smaller on purpose; `[art]` holds those.
- `trims` (the name of a layout under `assets/trims/`): every face that draws one of its color
  sheets sits on one strip (`check_faces`, ADR 0125). A face across strips or off them is an
  error, a stretched or far-off one a warning; a layout that does not exist or cannot be read is
  an error, and a kit none of whose parts draws its sheets is told.

`palette` (ADR 0123) is held too: the project has it, a part's or a run's model that
declares a palette declares this one, and a warning says so when none draws it.

### 4. `kit stress` is a scene, not a renderer

The assemblies that break kits (every variant, a closed ring, a stack of three, every pair of
corners, a stair on a 30 degree slope) are written as a scene file, deterministic to the byte,
with one camera per assembly; its sheet is the headless renderer's picture of those cameras. The
same file opens in the editor to look closer.

### 5. A run is a pure expansion of a path into pieces

`run::expand(input)` takes the path's points and shape (`trino_core::path`, ADR 0108), the kit's
run, a seed and how to follow the ground, and returns the pieces, the joints and what is wrong.
Whole segments per span, at even arc distances, stretched at most `stretch` to fill it; a segment
reaches from one point of the path to the next. On a slope a segment is sheared, so its ends stay
vertical and meet face to face; in steps it stays level. At a turn the two ends are lengthened by
half the depth times `tan(turn / 2)`, which closes the wedge on the outside. A corner of a
straight path sharper than `max_turn` splits the path into spans and is reported: it needs a
corner part, and a doubled point does the same on a smooth path. Two ends that reach past a
joint share a plane on top: past 5 cm of it (or the run's `max_gap`, if wider) that is said. A
run is laid with at most 1024 segments, and a point that is not a number is refused. A segment's
thickness is the run's `depth`, else its model's bounds; a platform that has neither is warned,
since its corners would differ. Variants come from the seed and never repeat beside themselves.
The resolve turns the pieces into ordinary items, so later stages cannot tell a run from a row
placed by hand.

A sheared box collides as its world bounds, which would make a wall heading at 45 degrees as
thick as a segment is long. So a piece whose box is sheared hands its collider to an item of its
own, `<name>#collider`, turned about Y only and as tall as the segment plus its rise. The drawn
item keeps the shear. No new field: a collider without a model is what a scene already has.

Casts, rays and overlaps meet that box exactly. The character controller does not: it meets
every turned box as its world bounds (ADR 0035 §17), which for a 3 m segment at 45 degrees
stand 1.5 m past its face. So a turned box is also cut along its length into equal ones until
its bounds stand at most 0.25 m out (`L / (2N) * sin 2a`, at most 8): six for a 3 m segment
at 45 degrees, one (no cut) within about 4.8 degrees of an axis. Each carries its own share of
the slope's rise. The boxes after the first are `<name>#collider-2` and so on; each is one more
solid and one more collider-only node on every platform (the test's 40 m quarter circle: 59
boxes for its 14 segments, and as many again where the cap collides, as the test's does and the
old town's does not). The 0.25 m that is left belongs to the
controller, not to kits.

The ground a run follows is the scene's own: the solids of the entities tagged `ground`, or on
the `ground` layer of `assets/physics.ron`. The resolve walks the scene once, collects them, and
walks it again when a run asks for the ground. Mesh colliders give no solid, so a run does not
follow a mesh terrain yet: that needs the ground service of #375.

Rejected: writing the pieces into the scene file. A path moved would leave them behind, and a
40 m wall is dozens of entities to diff.

### 6. Loosen is kept as seed and limits, and applied by the resolve

`loosen: (seed, turn, offset, scale)` on an entity; the authored transform stays. The resolve
turns each instance's matrix (seed mixed with its name path) so the drawn model, the
collider and the children move together, or physics and picture part ways. Where a kit is known
(the entity's `kit`, or its run's), the limits are cut so no point of the part's bounds, and so no
socket, drifts more than half of what the parts hide (`hide`, 5 cm by default): two neighbors
moving apart stay within it. `scene check` warns when the asked limits are cut.

Rejected: writing loosened transforms into the file. It loses the authored grid, so doing it
twice drifts and undoing it needs the old values.

### 7. Floating foundations are found against the scene's ground

`scene check` casts down from the four corners of each `foundation` part's footprint at the
model's lowest point and names the parts that float and by how much. The part is the entity's
`kit` field; the ground is the one of section 5. A scene with no ground says nothing.

### 8. The editor: a Kit tab opened on demand

The tab strip is full at 960 px, so Kit opens from the Window menu, beside the Inspector. A part
picked there follows the pointer in the Scene view and clicks into the nearest free socket it may
join (`kit::snap`, tested without a window; a way that closes onto a second socket wins), else the
grid. `[` and `]` turn, `B` changes the variant, `N` replaces the selected parts of the same kind
keeping their overrides. A placed part records its `kit` field. Each placing or replacing is one
undo step. Arrange > Loosen writes `loosen` on the selection (again gives the next seed) with
limits cut to what the part's kit hides, and "Take loosening off" removes it.

## Consequences

- A kit part must be modeled to its footprint with borders left untouched; `kit check` says when
  it is not.
- Borders are compared as outlines in the socket's plane: two parts with the same outline and
  different surfaces behind it pass.
- Snapping considers parts standing at any yaw that are not scaled; a tilted or scaled instance
  has no sockets to snap to.
