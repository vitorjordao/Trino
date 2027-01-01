# The stages, one by one

Each stage says what to do, the command or snippet that closes it, and the traps. The
commands name `hill` and `cottage`: a scene and a house made with `cottage.py`, as an
example. Put your own names there. Both live
in a project of their own, where `cargo xtask` is `cargo trino`.

The scene of the examples, to start one of your own (scene v15):

```ron
(
    version: 15,
    name: "hill",
    environment: (
        clear: (168, 190, 214),
        camera: (eye: (7.0, -1.9, -11.0), target: (0.0, 1.9, 0.0), fov: 50.0),
        light: (dir: (-0.75, -0.55, 0.45), color: (255, 224, 178), ambient: 0.42, ambient_color: (150, 168, 205)),
        shadows: Some((distance: 40.0)),
    ),
    entities: [
        (
            name: "slope",
            transform: (pos: (0.0, -5.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (15.0, 10.0, 10.0)),
            model: Some((path: "models/slope", material: Some("materials/grass"))),
            collider: Some((shape: Ramp(size: (2.0, 1.0, 3.0), dir: PosZ), offset: (0.0, 0.5, 0.0))),
            shadow: Some((cast: None, receive: true)),
        ),
        (name: "cottage", transform: (pos: (0.0, 0.9, 0.0), rot: (0.0, 180.0, 0.0), scale: (1.0, 1.0, 1.0)), prefab: Some((path: "prefabs/cottage"))),
        (name: "player", transform: (pos: (7.0, -1.9, -11.0), rot: (-14.0, -32.5, 0.0), scale: (1.0, 1.0, 1.0)), camera: Some((fov: 50.0))),
        (name: "plan", transform: (pos: (0.0, 40.0, 0.0), rot: (90.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), camera: Some((fov: 30.0))),
    ],
)
```

`models/slope` is a fake object, `(shape: Ramp(size: (2.0, 1.0, 3.0)), color: (170, 170, 180, 255), pivot: Bottom)`
in a `.prim.ron`. A camera looks along +Z at `rot: (0, 0, 0)`; a positive X turn looks down.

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
cargo xtask physics query scenes/hill.scene.ron --drop 7.0,20,-11.0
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

- `height_m` is the drawing's own height, lowest to highest pixel: crop nothing off it.
- The paper's color must not be used inside the drawing (it would be a hole). A PNG with a
  transparent background is safest.
- Frame: Blender is Z up, the front looks at **−Y**, the floor inside is z = 0.
- No drawing was given? Draw one. Plain rectangles at 1 px = 1 cm are enough to find a wrong
  proportion, and a script can write them.

Gate: the openings and the ridge of the model fall on the drawing's. `cottage.py` given a
drawing as its third argument puts both side by side at one scale in `target/art/drawing.png`
(the openings are red there). A person says yes.

## 3. Kit

A kit is a few parts that make many houses. Trino has no kit format or kit check yet (#370):
a part is a model, a house is a prefab, and the rules are yours to hold.

- **One footprint.** Pick a width (3 m is usual) and a step of half of it. Every wall part is
  a multiple. Set the editor's snapping steps to it (the magnet; Ctrl while dragging, V for
  a vertex).
- **One origin rule:** the part's corner or middle at floor height, the same in all.
- **Foundation in every wall:** the wall goes on 3 to 4 m under the floor, 6 to 8 m for
  houses made for hills. Then any slope takes the house without a new model.
- **Parts to start with:** wall, wall with a door, wall with a window, corner, gable, roof
  middle, roof end, beam, step. Add a part when a house needs it, not before.
- **Corners:** the texture must run around them, or a post or a column of stones hides the
  seam.
- **The inside is another model** than the outside, with its own light and its own cell.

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

- **Pixels per metre** = the texture's width ÷ the metres one repeat covers. A 512 texture
  over 2 m is 256 px/m: one texture pixel per screen pixel at 4.5 m on a 1080-line PC.
  Choose one number for the place and hold every surface within half and twice of it. It is
  not measured for you yet (#363): write it beside each texture, and keep UVs **in metres**
  so it can't drift (`Part.face` in `cottage.py` divides metres by `SPAN`).
- **Few materials:** four or five repeating textures make a village. Vary with tint and
  vertex color before adding one.
- `mipmaps = true` on every texture that repeats into the distance (power of two; PC and Web):
  without it a far wall shimmers.
- One part of a model has one texture (`submeshes`), and each part is a draw: three or four
  materials a house, not ten.
- **Consoles:** 64×64 or less on the N64; the format decides (`texture inspect` says why).

```sh
cargo xtask texture inspect sprites/brick
cargo xtask texture report --platform n64
```

`texture report` counts the top level only: a mipmap chain adds a third on the PC and the Web.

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

`textures` maps the **Blender material's name** to a sprite.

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
- **Leave out what nobody sees:** the face of a beam against its wall, the underside of the
  floor. It still costs N64 time.

```sh
cargo xtask model inspect models/cottage --submeshes --topology
cargo xtask model shot models/cottage --view front,side,three_quarter,top --out target/shots/cottage.png
```

Two warnings are expected here: `origin is not at the base` (the floor is the origin, the
foundation goes under it) and open borders where a part stands against another. Say so once in
the manifest: `topology = { allow = ["open-borders", "islands"], reason = "parts stand against
each other" }`. Slivers and inconsistent edges are not expected: cut the long face, turn the
wrong one.

In `orient.png` blue is a front face and red a back one: red seen from outside is a hole,
except through an opening and from below.

## 7. Assemble

The house is a prefab, and the street is instances of it:

```ron
(
    version: 14,
    root: (
        name: "cottage",
        children: [
            (
                name: "shell",
                model: Some((
                    path: "models/cottage",
                    materials: ["materials/stone", "materials/plaster", "materials/tiles", "materials/timber"],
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
                        model: Some((path: "models/cottage_room", materials: ["materials/plaster", "materials/stone", "materials/timber"])),
                    ),
                ],
            ),
        ],
    ),
)
```

- `materials` follows the order `model inspect --submeshes` prints; a part without an entry
  isn't drawn.
- **Nothing floats.** Ask the ground its height under each corner of the house:

```sh
cargo xtask physics query scenes/hill.scene.ron --drop -2.7,20,-2.1
```

  The floor must be over the highest answer (or the ground comes in), and floor − foundation
  under the lowest, with 1 m to spare. Nothing checks this for you yet. The
  editor's Drop to surface and its surface snap are for small things: they stand the lowest
  point on the ground, and a house's lowest point is its foundation.
- **Break the copies:** turn a house 3 to 10°, move it off the line, change one thing of each
  neighbour: height (a longer foundation shows), roof color, which side the door is. No two
  equal houses side by side, and no same stain twice in a picture.
- **Long things are runs:** a wall, a kerb or a fence is a segment repeated, with an end.
  GameObject › Arrange › Array makes up to 256 copies in the editor.
- **A turned house and its room:** a cell is a box along the world's axes, so a room turned
  45° gets a cell bigger than itself, and it can cover the neighbour's. Turn houses with rooms
  by 90°, or make the cell smaller.

Gate: `cargo xtask scene check`, the heights above, and the plan shot: is there a repeat?

## 8. Tie together

What makes parts one place is what goes over the joins.

1. **Value first:** darker at the foot of a wall and under the eaves, in vertex color
   (`dirt` in `cottage.py`). It costs nothing and works on every target.
2. **Marks** where a cause is: a leak under a sill, soot over a hearth, a worn step. On a
   **flat** wall, a quad in its plane with a `decal: true` material. On a **crooked** wall,
   the wall's own faces again as another model, or the mark sinks into it. Added at the end of
   `cottage.py`, this makes a damp band that fits exactly:

   ```python
   SPAN["mark"] = 1.0
   p = Part("cottage_damp")
   p.wall("y", -HY, -1, -HX, HX, 0.0, FOOT, "mark", (DOOR, WINDOW))
   ns["export_glb"]([p.object().name], f"{OUT}/assets/shared/models/cottage_damp.glb", animations=False)
   ```

   Its entity stands exactly where the house stands. The light version of a house is another
   wall: give it no mark (`platforms: (n64: Some((disabled: true)))`).
3. **Cover the seam** between wall and ground: stones, a plank, a tuft as a small model. This
   is what stops a house from looking like a toy on a table.
4. **Small things with a reason:** the barrel under the gutter, the broom by the door. Three
   that tell something beat thirty that fill.

A decal is a draw of its own: on the N64 plan for 8 in view at 60 fps, 16 at 30 (ADR 0066).
Marks with one texture go in one mesh.

Gate: the same camera before and after. If you can't say what got better, take it out.

## 9. Light and shadow

- **Low sun from the side** (20 to 35° over the horizon, across the street, not along it): it
  shows relief and throws the eaves' shadow on the wall. Sun from behind the camera flattens
  everything.
- **Warm sun, cool shade:** `color` warm, `ambient_color` blue, `ambient` 0.35 to 0.5.
- **The ground takes shadows only if it says so** on the 3DS and the N64:
  `shadow: Some((cast: None, receive: true))`.
- **The sun's shadow map covers `distance` metres** (40 unless set). Further is blurrier, not
  only farther: 100 m on one map spreads the same pixels over 2.5 times the width.
- **Inside:** its own lamp (`light` component), darker than the street. From the door the
  player should see one lit thing in the dark.

Two hours with the same camera, without a second scene in the project:

```sh
sed 's/dir: (-0.75, -0.55, 0.45)/dir: (0.85, -0.25, 0.35)/' scenes/hill.scene.ron > target/evening.scene.ron
cargo xtask scene shot target/evening.scene.ron --camera player --out target/shots/evening.png
```

Gate: both hours hold. A place that works at one sun angle only is painted light, not form.

## 10. Measure

```sh
cargo xtask scene budget scenes/hill.scene.ron
cargo xtask assets report --platform n64
```

`scene budget` looks from the scene's own `environment.camera`, not from a camera entity: put
the worst view there (the longest, over the most roofs). Read, in order: `draws`; on the N64
the milliseconds and the reasons under `off the RSP fast path`; `sent but unseen`; the
shadows line.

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
materials per model · a light version for distance · fewer triangles.
