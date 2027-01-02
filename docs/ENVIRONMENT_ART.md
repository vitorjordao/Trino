# Making a place

How to make a house, a street or a village that holds when the player stands a metre from the
wall, and when they see it from the hill. This page is for people, with Blender and the editor.
Agents follow the same stages in the
[environment-art skill](../.agents/skills/environment-art/SKILL.md), which has the commands and the
traps; its [decision tables](../.agents/skills/environment-art/references/decisions.md) are worth
reading whoever you are.

To place things in the editor, read [EDITING_LEVELS.md](EDITING_LEVELS.md). For files, textures and
the manifest, [ASSETS.md](ASSETS.md).

## The idea in five lines

1. Study a real place, draw it flat and at true size, then build the **whole** street in grey.
2. Model only what changes the outline. The middle of a wall is a flat face with a texture.
3. Make few parts and use them often; make no two neighbours equal.
4. Cover every join: dirt, a post, stones at the foot of the wall.
5. Measure on every target while it is still easy to change.

## The stages

| Stage | You have at the end | You go on when |
|---|---|---|
| 0. Study | A page of photographs and drawings, each with its source and what it taught | You can say in one sentence what makes the place itself |
| 1. View | A plan from above: where the player walks, how near they get | Every surface is marked **far**, **edge** or **near** |
| 2. Drawing | Front and side, no perspective, with a person for scale | Somebody else looked at it and said yes |
| 3. Kit | The list of parts, their width, and how they join | Two parts side by side neither gap nor overlap |
| 4. Blockout | The whole place in grey boxes, with the sun | Three views from where a player stands read well in grey |
| 5. Surfaces | Four or five textures that repeat | Every surface has about the same pixels per metre |
| 6. Model | The parts | The black outline alone says what each one is |
| 7. Assemble | The street, from prefabs | Nothing floats, and the plan shows no repeat |
| 8. Tie together | Dirt, marks, small things with a reason | The same view got better, and you can say why |
| 9. Light | A sun and the lamps inside | It works at two hours of the day |
| 10. Measure | Draws, triangles, memory, milliseconds | It fits on the weakest target you ship |

Most places that look wrong were wrong at stage 4. Go back there before adding anything.

## Far, edge, near

- **Far:** the player never gets close. A flat face and a texture, or a plain color.
- **Edge:** the face is flat, but its border is seen against the sky: a ridge, the eaves, a
  corner, a parapet. Model the border. Most of a town is this.
- **Near:** the player stands against it. Model it: the door frame, the step, the table.

Mark surfaces, not houses. The side of a house by the road is near, and its back is far.

## Build a house

**In Blender** (Z up, the front looks at −Y, one unit is a metre, the floor inside is z = 0):

1. Put the drawing on a plane behind your work, at true size.
2. Walls first, with their openings off the axis. Let them go on **3 to 4 m under the floor**: the
   house then stands on any slope.
3. Bend it a little: more at the foot, less above, a ridge that sags. A few centimetres are enough.
   A face bends only where it has vertices, so cut the walls and the beams that lie on them alike.
4. The roof has a thickness and stands 30 to 40 cm past the wall. Posts and beams stand out from
   the plaster, and throw a shadow.
5. The inside is **another model**, with its own walls, floor and ceiling.
6. Give each surface a material with a plain name (`stone`, `plaster`): the name is how the
   manifest finds its texture.
7. Make a light copy for distance and for the N64: the same outline and the door, no window, no beams,
   and no face longer than 3 m.
8. Where two bent parts meet, let one go 2 to 4 cm into the other, or light comes through.

`references/cottage.py` in the skill makes exactly this house by script, if you would rather start
from one that works:

```sh
blender -b --factory-startup -P .agents/skills/environment-art/references/cottage.py -- <engine folder> <project folder>
```

**In the manifest** (`assets/manifest.toml`): `mirror_x = true`, or the door is drawn on the other
side; `submeshes = true` and `textures = { stone = "sprites/stone", .. }` for a house with several
textures. Each of its materials is a draw, so three or four are plenty.

**In the editor:**

1. Make a prefab: the outside, and the room as a child with **Add component › Cell (room)**. Add
   colliders, or the player falls through the floor: a box for the foundation, one for each wall, two
   beside the door and one over it.
2. Put it on the ground by its height: drag the Move tool's Y arrow until the floor is just over
   the ground at the highest corner. Not with **Drop to surface** nor with the surface snap (Ctrl +
   Shift): both stand the *lowest* point of a thing on the ground, which is right for a barrel, and
   here is the bottom of the foundation.
3. Copy it along the street and break the copies: turn, height, color of the roof, a prefab variant
   with the door on the other side.
4. For a wall, a kerb or a fence, make one segment and repeat it (**GameObject › Arrange › Array**).
5. Add cameras where a player stands. They photograph the same view at every stage:

```sh
cargo trino scene shot scenes/village.scene.ron --camera street --out target/street.png
```

(`cargo xtask scene shot` in the engine's own repository.)

## What looks wrong, and where to look

| You see | It is usually |
|---|---|
| A row of boxes | The outline: same height, same roof, straight ridges. Not the textures |
| Toys on a table | A clean line where walls meet the ground: dirt, stones, a plank |
| The same stone again and again | A texture that repeats in plain sight: another tint, something in front |
| One wall sharp, the next one blurred | Different pixels per metre: fix the UVs |
| A flat wall, however good the texture | The sun is behind the camera. Turn it to come from the side |
| A house in the air | The camera may be under the ground (it is not drawn from below), or the foundation is short |
| A door high over the grass | The floor is level with the highest corner of the slope. Put the door on the uphill side, or build steps |
| The grass lit from inside the house | A lamp shines through walls: make its radius smaller |
| A mark that vanished from a crooked wall | A flat decal inside a wall that bends. Cut the mark from the wall's own faces |
| Dull, though nothing is wrong | No difference of height, of light, or no reason for the place to be there |

## What each target gets

One scene serves all of them; an entity changes its model or hides on a console (Inspector ›
Platforms).

| | PC and Web | Nintendo 3DS | Nintendo 64 |
|---|---|---|---|
| Textures on one house | Up to 8, a draw each | The same, and a textured model costs the CPU | The same; 4 KB for a texture |
| Mipmaps | Yes (`mipmaps = true`) | No | No |
| The sun's shadow | A shadow map, 40 m unless you say more | Flat shadows, on flat ground only | Round shadows, on flat ground only |
| Shade in corners | On the screen, or baked | Baked (`ao` on the model) | Baked |
| A decal | Yes | Yes | Yes; plan for 8 in view at 60 frames a second |

## What is there, and what is not

Trino draws a wall with a color texture, vertex colors and the sun's light per vertex or per pixel.
On the PC and the Web a material can also carry normal and roughness maps, parallax (depth in the
height map, [ADR 0122](adr/0122-parallax-occlusion.md); the outline stays flat) and layered pictures;
the consoles draw the color. Kits with sockets and their check, trim sheets, lighter copies made by
the bake, and doors that hide a room work today. Plants scattered by rules and moved by the wind do
too, with limits ([ADR 0130](adr/0130-foliage.md)): the base N64 grows none, and a game draws a baked
scene's plants itself.

These are planned, in the epic [#381](https://github.com/vitorjordao/Trino/issues/381), and
**do not work today**: decals thrown over any shape
([#373](https://github.com/vitorjordao/Trino/issues/373)), terrain
([#375](https://github.com/vitorjordao/Trino/issues/375); until then the ground is a mesh made in
Blender) and merging far houses ([#378](https://github.com/vitorjordao/Trino/issues/378)). Plan a
place for what exists, and keep the drawing.

## Other people's work

Study other games as much as you like, with notes: how many parts, how wide, how deep, how they
join. **Nothing of theirs goes in the repository or a build**: no model, no texture, no tracing. What
you ship is yours, or CC0 with its source written in the manifest
([ASSETS.md](ASSETS.md), `origin`).
