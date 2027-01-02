# Making a place

How to make a house, a street or a village that holds when the player stands a metre from the
wall, and when they see it from the hill. This page is for people, with Blender and the editor.
Agents follow the same stages in the
[environment-art skill](../.agents/skills/environment-art/SKILL.md), which has the commands and the
traps; its [decision tables](../.agents/skills/environment-art/references/decisions.md) are worth
reading whoever you are.

The engine's reference place is a crooked street of seven houses,
`scenes/old-street.scene.ron`. [OLD_STREET.md](OLD_STREET.md) has its cameras, its budgets and what
each feature cost on it.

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

![Four views of the same crooked street: plain grey boxes under a sun; the finished stone and timber houses on a bare road; the same with a handcart, ivy, grass, bushes and stains; and the same under a low warm sun with long shadows](media/environment-art/stages.jpg)

*The old street's `street` camera at stages 4, 6, 8 and 9, each derived from the finished scene.*

## Far, edge, near

- **Far:** the player never gets close. A flat face and a texture, or a plain color.
- **Edge:** the face is flat, but its border is seen against the sky: a ridge, the eaves, a
  corner, a parapet. Model the border. Most of a town is this.
- **Near:** the player stands against it. Model it: the door frame, the step, the table.

Mark surfaces, not houses. The side of a house by the road is near, and its back is far.

![The old street from above in three colors: the ground, the kerbs, the garden walls and the ground floors facing the road red; roofs, chimneys, corner stones and upper floors yellow; the backs of the houses, the trees and the land behind blue](media/environment-art/far-edge-near.jpg)

*The `birdseye` camera by this rule: red is near, yellow is edge, blue is far. The ground is one mesh and has one color.*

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

![On the left a line drawing of a cottage front with a person 1.75 m tall, a door, a window, posts, stone below and plaster above; on the right the same front as the engine draws it, with the door, the window and the posts in the same places](media/environment-art/cottage.jpg)

*The cottage's front: the drawing from the script's own measures, and the model it builds.*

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
   Parts that many houses share are a **kit**: **Window › Kit** places them on their sockets.
5. Add cameras where a player stands. They photograph the same view at every stage:

```sh
cargo trino scene shot scenes/village.scene.ron --camera street --out target/street.png
```

(`cargo xtask scene shot` in the engine's own repository.)

## Marks, damp and plants

- **A leak, a crack, a stain, a poster** is a *decal*: drop a decal material on a surface in the
  editor. It is cut from the wall as it is, crooked or not, on every target. The wall must be
  **static** (the editor makes it so).
- **Damp and moss that differ from house to house** are painted on each copy (the brush, **B**) or
  worked out from the surroundings.
- **Grass and ivy** are scattered by a rules file (**Add component › Foliage**).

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
| A mark that vanished from a crooked wall | A flat quad inside a wall that bends. Use a decal, which is cut from the wall |
| Dull, though nothing is wrong | No difference of height, of light, or no reason for the place to be there |

## What each target gets

One scene serves all of them; an entity changes its model or hides on a console (Inspector ›
Platforms).

| | PC and Web | Nintendo 3DS | Nintendo 64 |
|---|---|---|---|
| Textures on one house | Up to 8, a draw each; or a palette, one draw | The same, and a textured model costs the CPU; a palette is flat colors | The same; 4 KB for a texture |
| Normal and roughness maps, parallax | Yes | No | No |
| Stones that break a corner's outline (`relief_edges`) | Yes, on a few pieces | Only if asked for | Only if asked for |
| Mipmaps | Yes (`mipmaps = true`) | No | No |
| The sun's shadow | A shadow map, 40 m unless you say more; up to 4 maps for a long street | Flat shadows, on flat ground only | Round shadows, on flat ground only |
| Shade in corners | On the screen, or baked | Baked (`ao` on the model) | Baked |
| A decal | Yes | Yes | Yes, but each costs the CPU: few, or painted into the colors |
| Plants | Every plant | Merged patches, from models made for it | The same with the Expansion Pak; none without |

![The old street's street camera on PC, 3DS and N64](media/old-street/targets.jpg)

The old street's `street` camera: PC, 3DS and N64, each drawn by the PC renderer in that target's
look (not an ares or Azahar frame).

## What is there, and what is not

Trino draws a wall with a color texture, vertex colors and the sun's light per vertex or per pixel.
These work today, each with its limits:

- On the PC and the Web: normal and roughness maps
  ([ADR 0121](adr/0121-surface-maps.md)), parallax, which gives depth inside the outline
  ([ADR 0122](adr/0122-parallax-occlusion.md)), palettes and layered pictures
  ([ADR 0123](adr/0123-surface-palettes.md)), and sun shadows in up to four maps
  ([ADR 0135](adr/0135-sun-shadow-cascades.md)).
- Edges that break the outline ([ADR 0124](adr/0124-relief-that-breaks-the-outline.md)). They cost
  thousands of triangles a model, so keep them for a few pieces the player stands near.
- Kits with sockets, trim sheets, decals, paint on each copy
  ([ADRs 0125 to 0129](README.md)).
- Lighter copies for distance, made by the bake, merging of small pieces and one stand-in for a
  far building ([ADR 0132](adr/0132-levels-of-detail-made-by-the-bake.md),
  [ADR 0134](adr/0134-static-merging-and-proxies.md)). Merging earns little on the PC.
- Rooms behind doors that open and shut ([ADR 0133](adr/0133-house-interiors.md)).
- Plants scattered by rules, moved by the wind ([ADR 0130](adr/0130-foliage.md)). The base N64
  grows none. The wind is written in the scene and moves them on the PC and the Web. A lawn can
  also be painted by hand.

**Not there:** terrain. The ground is a mesh made in Blender, and whether the engine gets a terrain
of its own is still undecided ([ADR 0131](adr/0131-ground-in-blender.md)).

## A second house, from the skill alone

A fresh agent got the skill and a front and a side drawing, and built a candle maker's house for
the old street (GitHub #364). The pictures are the PC renderer's, the last one in its N64 look.

![The model half over its two drawings; the house from the street, from before its door and in the N64 look](media/environment-art/second-house.jpg)

From the `street` camera it costs 9 PC draw calls (286 to 295) and 5,316 triangles, and in the N64
look 6 draws and 292 triangles. It is not in the street's scene: with its lawn the street draws 294
of its 300, and the house would pass them. What it taught went into the skill: count a draw per
material before modelling (its first try cost 21), the street is also a game with exported code,
colliders of its own and goldens, and a console's copy of a house takes no PC map.

## Other people's work

Study other games as much as you like, with notes: how many parts, how wide, how deep, how they
join. **Nothing of theirs goes in the repository or a build**: no model, no texture, no tracing. What
you ship is yours, or CC0 with its source written in the manifest
([ASSETS.md](ASSETS.md), `origin`).
