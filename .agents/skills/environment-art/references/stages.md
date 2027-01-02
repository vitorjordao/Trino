# The stages, one by one

Each stage says what to do, the command or snippet that closes it, and the traps. The
commands name `hill` and `cottage`: a scene and a house made with `cottage.py`, as an
example. Put your own names there. Both live
in a project of their own, where `cargo xtask` is `cargo trino`. A block that says **in the
engine's folder** runs there, on the engine's own kit or on the old street
(`scenes/old-street.scene.ron`).

The scene of the examples, to start one of your own (scene v18):

```ron
// A cottage on an 18 degree slope, its door on the uphill half of a side wall, seen from where a player walks.
(
    version: 18,
    name: "hill",
    environment: (
        clear: (168, 190, 214),
        camera: (eye: (-9.0, -0.4, -6.0), target: (0.0, 2.2, 0.0), fov: 50.0),
        light: (dir: (0.75, -0.55, 0.45), color: (255, 224, 178), ambient: 0.42, ambient_color: (150, 168, 205)),
        shadows: Some((distance: 40.0)),
    ),
    entities: [
        (
            name: "slope",
            tags: ["ground"],
            transform: (pos: (0.0, -5.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (15.0, 10.0, 10.0)),
            model: Some((path: "models/slope", material: Some("materials/grass"))),
            collider: Some((shape: Ramp(size: (2.0, 1.0, 3.0), dir: PosZ), offset: (0.0, 0.5, 0.0))),
            shadow: Some((cast: None, receive: true)),
        ),
        (name: "cottage", transform: (pos: (0.0, 1.05, 0.0), rot: (0.0, -90.0, 0.0), scale: (1.0, 1.0, 1.0)), prefab: Some((path: "prefabs/cottage"))),
        (
            name: "step-1",
            transform: (pos: (-2.27, 0.34, 1.22), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            model: Some((path: "models/step", material: Some("materials/stone"))),
            collider: Some((shape: Box(size: (0.35, 1.0, 1.3)))),
        ),
        (
            name: "step-2",
            transform: (pos: (-2.62, 0.13, 1.22), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            model: Some((path: "models/step", material: Some("materials/stone"))),
            collider: Some((shape: Box(size: (0.35, 1.0, 1.3)))),
        ),
        (name: "player", transform: (pos: (-9.0, -0.4, -6.0), rot: (-13.5, 56.3, 0.0), scale: (1.0, 1.0, 1.0)), camera: Some((fov: 50.0))),
        (name: "door", transform: (pos: (-6.0, 1.9, 0.4), rot: (3.0, 84.0, 0.0), scale: (1.0, 1.0, 1.0)), camera: Some((fov: 60.0))),
        (name: "inside", transform: (pos: (1.2, 2.65, 1.6), rot: (8.0, -140.0, 0.0), scale: (1.0, 1.0, 1.0)), camera: Some((fov: 70.0, near: 0.1))),
        (name: "plan", transform: (pos: (0.0, 40.0, 0.0), rot: (90.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), camera: Some((fov: 30.0))),
        (name: "uphill", transform: (pos: (-6.0, 4.6, 9.0), rot: (14.0, 146.0, 0.0), scale: (1.0, 1.0, 1.0)), camera: Some((fov: 50.0))),
    ],
)
```

`models/slope` and `models/step` are fake objects, `.prim.ron` files: `(shape: Ramp(size: (2.0, 1.0,
3.0)), color: (170, 170, 180, 255), pivot: Bottom)` and `(shape: Box(size: (0.35, 1.0, 1.3)), color:
(255, 255, 255, 255), pivot: Center)`. A camera looks along +Z at `rot: (0, 0, 0)`; a positive X turn looks down.

## 0. Study

Collect 5 to 10 photographs or drawings of real places. For each one write the source and
**one** thing it taught. Ask in this order:

1. What makes it that place and no other? Roof angle, height of the stone foot, how near
   the houses stand, how the street bends.
2. How does it stand up? What carries the roof, what the beams rest on, where water runs
   off. A beam that carries nothing looks wrong even to who cannot say why.
3. Where is it worn? Feet, hands, rain, smoke.

Other games: `shipped-games.md`. Gate: the page exists, with sources.

## 1. View

- Decide where the player walks and the nearest they get to each surface.
- Put the cameras in the scene now: two or three places a player stands at eye height
  (1.6 to 1.7 m over the ground), one at the door, one inside, and `plan` from above.
- Grade every surface far, edge or near (the table in `SKILL.md`). In the blockout give the
  three grades three materials (grey, yellow, red) and shoot the plan:

```sh
cargo xtask scene shot scenes/hill.scene.ron --camera plan --out target/shots/plan.png
```

Trap: a camera under the ground draws the world without the ground, and the house seems to
fly. Ask for the height there first; the answer's second number is the ground:

```sh
cargo xtask physics query scenes/hill.scene.ron --drop -9.0,20,-6.0
```

It needs a collider on the ground.

## 2. Drawing

Front and side, flat (no perspective), one scale, with a person of 1.8 m beside it. Move the
openings off the axis, give two windows two sizes. Then the drawing goes on a plane in
Blender, at true size, and you model in front of it:

```python
ns = {"REPO": repo, "SCRATCH": out}
exec(open(f"{repo}/tools/blender/ref_tools.py", encoding="utf-8").read(), ns)
ns["elevation"]("front.png", height_m=4.7, name="front", figure_m=1.8)            # seen from -Y
ns["elevation"]("side.png", height_m=4.7, yaw=90.0, name="side")
```

- `height_m` is the drawing's own height, lowest to highest pixel, chimney included: crop nothing
  off it. It is `TOP` in `cottage.py`.
- The person (`figure_m`) has no material: you see it in the viewport, and a render without a light
  draws it black on black. Give it an emissive material first.
- **Two drawings that disagree** (an eave lower in one, a shed in only one of them): the front
  wins for heights and openings, the side for depths. Write down what you chose, and what you made up
  because no drawing shows it.
- **Read it in numbers.** At 1 px = 1 cm, a script that looks for where the color changes along a
  row and a column gives every edge. Don't guess from the picture.
- The paper's color must not be used inside the drawing (it would be a hole). A PNG with a
  transparent background is safest.
- Frame: Blender is Z up, the front looks at **−Y**, the floor inside is z = 0.
- No drawing was given? Draw one. Plain rectangles at 1 px = 1 cm are enough to find a wrong
  proportion, and a script can write them.

Gate: the openings and the ridge of the model fall on the drawing's. `references/review.py`
lays any exported model half over its two drawings, and writes `overlay.png`, `silhouette.png`
and `orient.png` (without `--front` and `--side`, the last two). In the engine's folder:

```sh
blender -b --factory-startup --python-exit-code 1 -P .agents/skills/environment-art/references/review.py -- "$PWD" <model.glb> target/review --front front.png --side side.png --px-per-m 100
```

- `--at-front u,v` and `--at-side u,v` say which pixel of a drawing is the model's origin
  (x 0, the floor): column and row from the top left. Without them the drawing's lowest line is
  the floor and the model's middle is the drawing's. A figure, a ground line or a scale bar in
  the drawing needs them.
- A model whose front looks at +Y in Blender's import needs `--turn 180`: the old street's
  exporter makes them so.

`cottage.py` takes the front and the side as its third and fourth arguments and puts each
beside the house at one scale in `target/art/drawing.png` (the openings are red there). A
person says yes.

## 3. Kit

A one-off house in a town that already has a kit needs no new one: model it, with the town's
materials and density. A kit pays from the third house.

A kit is a few parts that make many houses. A part is a prefab, a house is a prefab or a
scene, and `kits/<name>.kit.ron` says which parts join (`scene-authoring`, kits; ADR 0126).
`cargo xtask kit check <name>` holds footprint, origin, sockets, borders, z-fights,
foundations, texel density and trim sheets; `kit stress` draws the assemblies that break.

- **One footprint.** Pick a width (3 m is usual) and a step of half of it. Every wall part is
  a multiple. Set the editor's snapping steps to it (the magnet; Ctrl while dragging, V for
  a vertex).
- **One origin rule:** the middle of the part's floor (what `kit check` holds).
- **Foundation in every wall:** the wall goes on 3 to 4 m under the floor, 6 to 8 m for
  houses made for hills. Then any slope takes the house without a new model.
- **Parts to start with:** wall, wall with a door, wall with a window, corner, gable, roof
  middle, roof end, beam, step. Add a part when a house needs it, not before.
- **Corners:** the texture must run around them, or a post or a column of stones hides the
  seam.
- **The inside is another model** than the outside, with its own light and its own cell.

In the engine's folder, on its own kit (`kits/old_town.kit.ron`; the old street's is
`old_street`). The sheet is a picture of the assemblies: look at it.

```sh
cargo xtask kit check old_town
cargo xtask kit stress old_town --out target/shots/kit.png
```

Gate: two parts side by side don't gap or overlap. In Blender:

```python
exec(open(f"{repo}/tools/blender/measure_tools.py", encoding="utf-8").read(), ns)
print(ns["gap"]("wall_a", "wall_b")["gap_cm"])   # 0.0 touch; 2.0 a 2 cm hole; -2.0 a 2 cm overlap
```

`gap` wants closed parts; on open shells it only finds a crossing. Two faces in the same
plane (an overlap of 0 with the same facing) flicker: pull one back or delete it.

## 4. Blockout

Grey boxes and wedges for the **whole** place, with the real sun. Fake objects
(`*.prim.ron`) or simple Blender meshes; each goes in the manifest under the name the final
model will have, so replacing the file later keeps every reference.

Look for: a street that bends so its end is hidden; roofs at different heights; one thing
higher than the rest; a place where the sky comes down between two houses; light on one side
of the street and shade on the other.

```sh
cargo xtask scene shot scenes/hill.scene.ron --camera player --out target/shots/grey.png
```

Gate: three player cameras read in grey, on the PC and with `--platform n64`. Two houses that
look the same in grey will look the same with textures.

## 5. Surfaces

- **The first `scene shot` after a change bakes what changed**, and a format left to `auto` is
  measured when its texture bakes. With nothing changed nothing bakes (`"bake": "up to date"` in
  `--json`). While you repaint a large texture, a fixed format
  (`formats = { pc = "BC1", 3ds = "RGB565", n64 = "CI8" }`) bakes faster; go back to `auto` at
  stage 10.
- **Pixels per metre** = the texture's width ÷ the metres one repeat covers. A 512 texture
  over 2 m is 256 px/m: one texture pixel per screen pixel at 4.5 m on a 1080-line PC.
  Choose one number for the place and hold every surface within half and twice of it. Write
  it as `[art] texel_density` in the manifest: `model inspect`, `texture report`, `scene budget`
  and `kit check` then measure it, `scene shot --view density` shows it (ADR 0120). Keep UVs
  **in metres** so it can't drift (`Part.face` in `cottage.py` divides metres by `SPAN`).
- **Few materials:** four or five repeating textures make a village. Vary with tint and
  vertex color before adding one.
- `mipmaps = true` on every texture that repeats into the distance (power of two; PC and Web):
  without it a far wall shimmers.
- One part of a model has one texture (`submeshes`), and each part is a draw: three or four
  materials a house, not ten.
- **Consoles:** 64×64 or less on the N64; the format decides (`texture inspect` says why). A
  house's light copy takes the town's low materials and flat color, **never the PC's maps and
  textures**: they reach the N64 as 8×8, flat brown tiles and white plaster.
- **Maps, PC and Web** (ADR 0121): a normal and an ORM picture beside the color (`kind` on the
  sprite), named in the material. `parallax` on the walls seen near (ADR 0122) reads the
  height. `bake_light` on the color sprite paints the shade in for the consoles. House A's stone
  (`assets/materials/old-street/stone-deep.material.ron`):

  ```ron
  (version: 1, maps: (normal: "sprites/street_stone_n", orm: "sprites/street_stone_orm", height: "sprites/street_stone_h"), parallax: (depth_mm: 50, steps: 16, fade: (5.0, 9.0), shadow: false))
  ```
- **Borders on one strip texture:** a trim sheet (ADR 0125). **Several surfaces in one draw:** a
  palette (ADR 0123). Both are in `add-asset`.

```sh
cargo xtask texture inspect sprites/stone
cargo xtask texture report --platform n64
```

`texture report` counts the whole mipmap chain, a third over the top level on the PC and the Web.

In the engine's folder: the density view (grey is within tolerance, blue under, red over), the
trim sheets and the palettes.

```sh
cargo xtask scene shot scenes/old-street.scene.ron --camera wall --view density --out target/shots/density.png
cargo xtask trim check
cargo xtask palette check
```

**Where a texture comes from goes in the manifest.** Original, or CC0 with its source:

```toml
[sprites.plaster.origin]
kind = "downloaded"
author = "<who>"
source = "<the page it came from>"
license = "CC0-1.0"
```

`cargo xtask assets check` fails on an outside asset without license or source;
`cargo xtask assets credits` lists them.

## 6. Model

**Count the draws before you model.** A house costs a draw per material per model: make one
shell model with at most six materials, and give its room a far level. A first house with
its shell in three models and five materials in the room cost the old street 21 draw calls;
as one shell of six materials, with a far level for the room, it cost 9.

Run the example once, then change it:

```sh
blender -b --factory-startup --python-exit-code 1 -P .agents/skills/environment-art/references/cottage.py -- "$PWD" <project dir>
```

It writes three models and two sheets in `<project dir>/target/art/`. Declare them:

```toml
[models.cottage]
file = "models/cottage.glb"
mirror_x = true
submeshes = true
textures = { stone = "sprites/stone", plaster = "sprites/plaster", timber = "sprites/timber", tiles = "sprites/tiles" }
```

`textures` maps the **Blender material's name** to a sprite. Color goes in the texture and in the vertices
(`TINT`), and then every tool and target shows the same. `materials: [..]` on the entity gives each part a
surface instead (tint, gloss, emissive), in the order `model inspect --submeshes` prints: a part
without an entry isn't drawn.

- **Outline first.** Check `silhouette.png` before any small thing: black on white, is it a
  house, is it *this* house?
- **Crooked at the foot, straighter above,** and a ridge that sags. One function of position
  (`age`) for every part, so what touched still touches. A few centimetres: at 5 cm it is
  old, at 20 cm it falls.
- **Cut a wall only where something happens:** an opening, a bend, a change of color. `age`
  and `dirt` act on vertices, so a wall of one quad cannot bend.
- **Give the roof a thickness** and let it stand 30 to 40 cm past the wall. Its edge is what
  the eye reads.
- **Posts and beams stand proud** of the plaster by 5 cm or more, for the shadow they throw.
- **For the N64, no textured edge over 3 m, diagonals included.** A longer one that runs away from the
  camera has to be split, and that takes the whole draw from the RSP to the CPU. Walls, the roof's
  slope, gables, floors and ceilings: all of them. With 9 m faces the light cottage had 42 triangles
  and the scene took 6.2 ms; cut, with a door and the roof's underside added, it has 164 and the
  scene takes 4.5 ms (estimates). Cutting finer than needed costs again.
- **The light version keeps the door and the roof's underside.** Without the one, the steps lead to a
  wall; without the other, the roof's far edge floats in the sky.
- **Bent parts that meet share their cuts, or overlap by 2 to 4 cm.** `age` moves vertices: where only one
  side has one, light comes through. Wall and plinth, floor and wall, roof and eave.
- **Glass** is yours to add: `cottage.py` leaves windows open. A pane 5 cm inside, dark by day; at
  night the same pane in an unlit material.
- **Leave out what nobody sees:** the face of a beam against its wall, the underside of the
  floor. It still costs N64 time.
- **Helpers** (`tools/blender/arch_tools.py`, ADR 0127): foundations, bent beams, worn edges,
  roof edges and the dirt and occlusion masks. See `blender-asset/references/buildings.md`.
- **A hero edge** (a corner the player stands at): `relief_edges = { material =
  "materials/stone-deep", width = 0.05, divisions = 3 }` in `[models.x]` (ADR 0124). The material
  needs a height map with a depth: `maps: (height: "sprites/stone_h", relief_mm: 40)`, or
  `parallax`. Keep it apart from a material that fake objects use: they have no texture
  coordinates, and `scene check` fails on maps there. `model inspect` prints the triangles it
  adds. Thousands of triangles: one or two pieces, each
  a small model of its own. On the whole example cottage the strips pass 200,000 and the bake fails.
- **Levels:** `lods = { levels = 3 }` in `[models.x]` and `lod: Auto` on the entity make the
  distance copies (ADR 0132). `model inspect` lists each level's triangles and where it starts.

```sh
cargo xtask model inspect models/cottage --submeshes --topology
cargo xtask model shot models/cottage --view front,left,three_quarter,top --out target/shots/cottage.png
```

Two warnings are expected here: `origin is not at the base` (the floor is the origin, the
foundation goes under it) and open borders where a part stands against another. Say so once in
the manifest: `topology = { allow = ["open-borders", "islands"], reason = "parts stand against
each other" }`. Slivers and inconsistent edges are not expected: cut the long face, turn the
wrong one.

`--view left` is the **right** side of the drawing (`side` and `right` are the other one): the view
is named from the model, not from who looks at its front.

In `orient.png` blue is a front face and red a back one: red seen from outside is a hole,
except through an opening and from below.

A model with levels, in the engine's folder:

```sh
cargo xtask model inspect models/street_corner_stone
```

## 7. Assemble

The house is a prefab, and the street is instances of it:

```ron
// A one-room house. Its floor is y = 0 and its foundation goes 3 m down, so it stands on a slope.
(
    version: 15,
    root: (
        name: "cottage",
        children: [
            (
                name: "shell",
                static: true,
                model: Some((
                    path: "models/cottage",
                    lod: [(distance: 40.0, path: Some("models/cottage_lite")), (distance: 160.0, path: None)],
                )),
                shadow: Some((cast: Mesh)),
                platforms: (n64: Some((model: Some("models/cottage_lite")))),
            ),
            (
                name: "room",
                transform: (pos: (0.0, 1.2, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
                vis: Some(Cell(size: (4.9, 2.4, 3.6))),
                children: [
                    (
                        name: "walls",
                        transform: (pos: (0.0, -1.2, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
                        model: Some((path: "models/cottage_room")),
                    ),
                ],
            ),
            // What a body touches. Blender (x, y, z) is (-x, z, -y) here: the door is at x 0.75 to 1.7.
            (
                name: "solid",
                children: [
                    (name: "floor", collider: Some((shape: Box(size: (5.4, 3.0, 4.2)), offset: (0.0, -1.5, 0.0)))),
                    (name: "back", collider: Some((shape: Box(size: (5.4, 2.5, 0.35)), offset: (0.0, 1.25, -1.925)))),
                    (name: "left", collider: Some((shape: Box(size: (0.35, 2.5, 3.5)), offset: (-2.525, 1.25, 0.0)))),
                    (name: "right", collider: Some((shape: Box(size: (0.35, 2.5, 3.5)), offset: (2.525, 1.25, 0.0)))),
                    (name: "front", collider: Some((shape: Box(size: (3.45, 2.5, 0.35)), offset: (-0.975, 1.25, 1.925)))),
                    (name: "jamb", collider: Some((shape: Box(size: (1.0, 2.5, 0.35)), offset: (2.2, 1.25, 1.925)))),
                    (name: "lintel", collider: Some((shape: Box(size: (0.95, 0.55, 0.35)), offset: (1.225, 2.225, 1.925)))),
                ],
            ),
        ],
    ),
)
```

- **A model stops nobody.** Without `solid` a player falls through the floor, and `scene check` says
  ok. Boxes are enough: the foundation, each wall, the wall on both sides of the door, the lintel.
  `physics check` warns that they overlap the slope: that is the foundation, and it is right.
- **Nothing floats.** Ask the ground its height just outside each corner of the house:

```sh
cargo xtask physics query scenes/hill.scene.ron --ray -2.2,20,2.8 0,-1,0
```

  The floor must be over the highest answer (or the ground comes in), and floor − foundation
  under the lowest, with 1 m to spare. Ground with bends needs the same question along the
  walls. `scene check` does this only for a kit's `foundation` parts, against solids tagged
  `ground` (ADR 0126). Ask with `--ray` near a wall: `--drop` lets a body fall, as wide as
  a player, and answers what it lands on. The editor's Drop to surface and its surface snap are for
  small things: they stand the lowest point on the ground, and a house's lowest point is its
  foundation.
- **The door is where the slope costs you.** The floor is level with the highest corner, so a door
  that looks downhill hangs over the ground: 1.5 m here. Put it on the uphill half of a side wall
  (this scene: 0.64 m, two steps), or build a landing and stairs, or level a yard with a wall.
  A player climbs boxes no taller than its `step_height`, which is **0 unless set**
  (`character` in `scene-authoring`); one `Ramp` collider over the stairs works for everybody.
- **Walk in before you call it done.** A body dropped inside lands on the floor, and one pushed
  through the door meets nothing. `--drop` takes the feet and needs the whole body free above them
  (under a ceiling with a collider, start 0.3 m over the floor); `--cast` takes the body's middle, 0.9 m over
  the floor:

```sh
cargo xtask physics query scenes/hill.scene.ron --drop 0,1.35,0
cargo xtask physics query scenes/hill.scene.ron --cast capsule:0.3,1.7 -4,1.95,1.22 0,1.95,1.22
```

- **The ground itself**, when a ramp is not enough, is a mesh from Blender in tiles:
  `collision = "visual"` in its `[models.*]` entry, and `collider: Some((shape: Mesh("models/ground")))`
  on its entity. Put grid lines under the house's walls, and no ground under its floor. The engine's
  own river (`scenes/showcase.scene.ron`) uses tiles of 8 m, split down to 2 m near the camera. Tiles
  are for the N64; on the PC each one is a draw. So: one mesh on the PC, tiles on the N64, and the PC's
  hidden there with `visible: Some(false)`, which keeps its collider. `disabled: true` takes the
  collider too, and the player falls through the ground on that console alone: `physics check` names
  such an entity, and `physics query --platform n64` asks the N64's version.
- **The sky is one flat color** (`clear`). A horizon is a far mesh in an `Unlit` material with no
  shadow: hills, a shore, a dome. On the N64 a mesh all around the camera always crosses the near plane:
  leave the dome out there, and keep the hills in pieces.
- **Break the copies:** turn a house 3 to 10°, move it off the line, change one thing of each
  neighbour: height (a longer foundation shows), roof color, which side the door is. No two
  equal houses side by side, and no same stain twice in a picture.
- **Long things are runs:** a wall, a kerb or a fence is a segment repeated, with an end.
  GameObject › Arrange › Array makes up to 256 copies in the editor, and a kit's run lays
  segments along a path.
- **Mark what never moves `static: true`.** Decals only land on static geometry, and the bake can
  merge it (ADR 0134).
- **Rooms behind doors:** one exterior cell for the street and a `Portal(open: false, ..)` at
  each door (ADR 0133). The recipe is in `scene-authoring`, "A house with an interior".
- **A turned house and its room:** a cell is a box along the world's axes, so a room turned
  45° gets a cell bigger than itself, and it can cover the neighbour's. Turn houses with rooms
  by 90°, or make the cell smaller.

Gate: `cargo xtask scene check`, the heights, the two walks above, and the plan shot: is there a
repeat?

## 8. Tie together

What makes parts one place is what goes over the joins.

1. **Value first:** darker at the foot of a wall and under the eaves, in vertex color
   (`dirt` in `cottage.py`). It costs nothing and works on every target.
2. **Marks** where a cause is: a leak under a sill, damp at the foot, soot over a hearth, a worn
   step. A **projected decal** (ADR 0129) is cut from the wall's own triangles, crooked or not,
   on every target. One more child of the house's prefab, on the front wall beside the door:

   ```ron
   (name: "damp", transform: (pos: (-0.8, 0.35, 2.1), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
    decal: Some((material: "materials/damp", size: (2.4, 0.7, 0.4), fade: 0.08))),
   ```

   It looks along its local -Z, so `pos` is just in front of the wall and `size` is width,
   height and depth (0.2 to 0.4 m: deeper also marks what is behind the face). The wall must be
   `static: true`, as the shell is in stage 7; on a wall with levels of detail `scene check` warns
   that the mark floats at the lighter ones. The material is any texture with alpha. The starter marks
   (`materials/decal-leak`, `-damp`, `-soot`, `-crack`, `-moss`, `-wear`) are in the engine's
   `assets/`, each with its `rect` in `scene-authoring`. A game of your own must list the scene
   under `[scenes]` in its manifest, or it shows no decals, plants or masks.
3. **Differences between copies:** `auto_masks: [Ground(height: 0.6), Occlusion(strength: 0.5,
   distance: 1.0)]` on the entity that draws the model. `Ground` rises from what is tagged or named
   `ground`, as the slope is. Then paint by hand with the editor's brush (B), or by command (ADR
   0128). Each painted copy is its own draw.

   ```sh
   cargo xtask paint fill scenes/hill.scene.ron cottage/cottage/shell --channel dirt --value 0.5 --where "y < 1.5"
   cargo xtask paint info scenes/hill.scene.ron
   ```

   A part of a prefab is named by its path: instance, prefab root, part. The paint is an override
   on the instance. A part of a prefab nested inside that one is refused: write `paint:` in the
   prefab that writes the part.
4. **Plants at the foot of walls and in corners:** a foliage rules file and a `foliage` on an
   entity (ADR 0130; `scene-authoring`). The engine's plants grow on the PC and the Web only.
   Paint a lawn's paths bare (`foliage paint`, or the brush), and give the scene a wind
   (`environment.wind`, PC and Web).
5. **Cover the seam** between wall and ground: stones, a plank, a tuft as a small model. This
   is what stops a house from looking like a toy on a table.
6. **Small things with a reason:** the barrel under the gutter, the broom by the door. Three
   that tell something beat thirty that fill.

Decals of one material, `order` and cell are one draw. On the N64 they are CPU draws: one mark
took a test scene from 2.60 to 4.65 ms (ADR 0129). There, leave the small ones out
(`platforms: (n64: Some((disabled: true)))`) or burn them into the vertex colors
(`Some((decal: Some(Burn)))`, which needs vertices where the mark is).

Gate: the same camera before and after. If you can't say what got better, take it out.

## 9. Light and shadow

- **Low sun from the side** (20 to 35° over the horizon, across the street, not along it): it
  shows relief and throws the eaves' shadow on the wall. Sun from behind the camera flattens
  everything.
- **Warm sun, cool shade:** `color` warm, `ambient_color` blue, `ambient` 0.35 to 0.5.
- **On the 3DS and the N64 only flat ground takes shadows,** and only if it says so: `shadow:
  Some((cast: None, receive: true))`. The shadow lands on the flat top of the entity's box, so
  **a slope gets none** (`scene budget` counts it all the same). There, paint the shade at the foot of
  the house in the ground's vertex colors.
- **The sun's shadow map covers `distance` metres** (40 unless set). Further is blurrier, not
  only farther: 100 m on one map spreads the same pixels over 2.5 times the width. For a street,
  `shadows: Some((distance: 60.0, cascades: 3))` (PC and Web, ADR 0135); it also removes the dots
  of light under eaves that one map leaves.
- **Inside:** its own lamp (`light` component), darker than the street. From the door the
  player should see one lit thing in the dark. A lamp **shines through walls**: keep its `radius`
  about the room's size, or the grass outside lights up. Start at `intensity: 0.8`: ambient and lamp
  together over about 1 turn a pale wall into flat patches of color.
  (Only two lamps, on the PC and the Web under
  `environment.linear_light`, can cast a shadow: `scene-authoring`.)

- **All of it too dark?** First a paler `ambient_color`; then `post: Some((exposure: 1.2))` in the
  environment (PC and Web only).

Two hours with the same camera, without a second scene in the project. An evening is another sun
**and** another sky and shade (a dome needs its own evening model):

```sh
sed -e 's/dir: (0.75, -0.55, 0.45)/dir: (0.85, -0.25, -0.35)/' -e 's/clear: (168, 190, 214)/clear: (222, 160, 124)/' \
  -e 's/color: (255, 224, 178), ambient: 0.42/color: (255, 176, 110), ambient: 0.35/' scenes/hill.scene.ron > target/evening.scene.ron
cargo xtask scene shot target/evening.scene.ron --camera player --out target/shots/evening.png
```

Gate: both hours hold. A place that works at one sun angle only is painted light, not form.

## 10. Measure

```sh
cargo xtask scene budget scenes/hill.scene.ron
cargo xtask assets report --platform n64
```

`scene budget` looks from the scene's own `environment.camera`: put the worst view there (the
longest, over the most roofs). `--camera <entity>` looks from a camera entity instead, and
`--camera x,y,z:x,y,z` from an eye to a target:

```sh
cargo xtask scene budget scenes/old-street.scene.ron --platform n64 --camera wall
```

**The old street's 300 is not `scene budget`'s `draws`.** It counts the PC's draw calls, after
instancing, at `street`; `draws` counts items before it (a house that added 21 calls, with some
tufts removed, lowered `draws`). The number is the Draws column of this table. In place of
`wall`, name your house's camera:

```sh
TRINO_STREET=pc:street,wall cargo test -p xtask --test old_street_shots pictures -- --ignored --nocapture
```

`scene budget` gives no milliseconds for the PC or the 3DS. The PC's, at 1080p High, of the
cameras named (run it alone on the machine, before and after):

```sh
TRINO_STREET=pc:street,wall cargo test -p xtask --test old_street_shots numbers -- --ignored --nocapture
```

Read, in order: `draws`; on the N64
the milliseconds and the reasons under `off the RSP fast path`; `sent but unseen`; the
shadows line. The reasons, and what to do:

| `off the RSP fast path` | Cure |
|---|---|
| `texture needing splits` | Edges under 3 m, or no texture on what is far |
| `fog needing splits` | The same, or no fog on the N64. In a trial, fog alone took the estimate from 17.9 to 34.9 ms |
| `translucent ..` | Hide smoke, glass and glows there: `platforms: (n64: Some((disabled: true)))` |
| `needs clipping`, `crosses the near plane` | Ground under the camera does this. Small tiles there, so that few triangles pay; nothing that surrounds the camera |
| `local light` | Shorter `radius`, or a bright material in place of the lamp |
| `decal` | Few of them, `Burn`, or none on the N64 (stage 8) |

`model inspect` prices a model as if the CPU drew it; a draw the RSP takes costs much less. So
inspect compares two versions of a model, and only `scene budget` says what the frame costs.

Real frames on the PC, in a window:

```sh
TRINO_SIM=native TRINO_QUALITY=high TRINO_FRAME_LIMIT=unlimited TRINO_SMOKE_FRAMES=300 \
  TRINO_SCENE=scenes/hill.scene.ron cargo run --release -p trino-app-pc
```

`TRINO_FRAME:` has `avg_us`, `low1_us`, `gpu_us` and `draws`; `TRINO_TEXTURES:` the texture
memory, mipmaps included. From a project outside the engine add `--manifest-path
<engine>/Cargo.toml`. A project's own game adds `TRINO_DRAW_REPORT=1`, the cost by model; the
scene player doesn't have it. Consoles: `cargo xtask test n64`, and the `n64-performance` skill.

**Spend less, in this order:** hide (a cell, a last `lod` level with `path: None`) · repeat one mesh · fewer
materials per model (or a palette) · a light version for distance (`lods`, `proxy: Auto`) · fewer
triangles. `static: true` merges, which pays only for many small different pieces (ADR 0134).
On the PC and the Web, what surrounds the camera and is mostly hidden (sky, far ring, ground)
takes `order: 1` in its material, so it is shaded only where nothing covers it.

In the engine's folder: where the draws and the overdraw are, and what merging did
(`--no-products` is the count without it).

```sh
cargo xtask scene budget scenes/old-street.scene.ron --platform n64
cargo xtask scene budget scenes/old-street.scene.ron --platform n64 --no-products
cargo xtask scene shot scenes/old-street.scene.ron --camera street --view overdraw --out target/shots/overdraw.png
cargo xtask scene shot scenes/old-street.scene.ron --camera street --view batches --out target/shots/batches.png
```
