---
name: environment-art
description: Build places for Trino — houses, streets, walls, ruins, rooms, a village on a hill — in stages with gates, from study and drawing to kit parts, grey blockout, models, assembly, dirt, light and measured cost on PC, Web, 3DS and N64, with today's tools (`scene shot --camera`, `scene budget`, `model inspect`, `physics query --drop`, `texture report`, `tools/blender/ref_tools.py`). Says when to model, texture or paint a detail, what to repeat and what to make once, and how to judge your own pictures. Use for "build a house/street/village/room", "make a modular kit", "the houses look like boxes", "the wall tiles visibly", "the house floats on the slope", "dress the scene", "too many draws in the town", or before modeling any building.
---

# environment-art: places that hold at 1 m and at 100 m

A street asked for at once comes out as a row of boxes. A place is made in stages, and each
stage has a gate: a picture or a command that says whether to go on. A proportion let
through in grey is paid for in every stage after it.

This skill owns the **order, the choices and the judging**. Others own the how:
`blender-asset` (modeling, export, console budgets), `scene-authoring` (scenes, prefabs,
materials as text), `add-asset` (textures, manifest), `n64-performance` and `profiling`
(cost). People and creatures: `character-art`.

| Reference | Read it when |
|---|---|
| `references/stages.md` | you start a stage: what to do, commands, traps |
| `references/decisions.md` | you choose how to make a detail, what to repeat, where the hours go |
| `references/review.md` | you have pictures and want to know what is wrong with them |
| `references/shipped-games.md` | you study another game or a photograph |
| `references/cottage.py` | you want working code: a one-room house with a foundation, openings, crooked walls, dirt, an inside and a light version |

## Before anything

1. **Which targets, which cameras.** `trino.toml` `[project] platforms` names the targets;
   the N64 is the ceiling of the design. Write down where the player stands and how near.
   (`scene check` asks for the models of those platforms only. A model with `platforms = ["pc"]`
   in a project that builds the N64 needs `platforms: (n64: Some((visible: Some(false))))` on
   its entity: it keeps its collider there. `disabled` takes the collider away too.)
2. **What Trino cannot do yet** (table below). Do not plan a wall on a normal map.
3. **Measure what is there:** `cargo xtask scene budget <scene>` and
   `cargo xtask texture report`. The same numbers at the end say what you spent.

In a project outside the engine every `cargo xtask` here is `cargo trino`, and
`tools/blender/` is in the engine's folder.

## Stages and gates

| Stage | What it decides | Gate today |
|---|---|---|
| 0. Study | What makes the place *that* place, and how it stands up | One page of references: source, and what each one taught |
| 1. View | Where the player stands; each surface is **far**, **edge** or **near** | A plan seen from above with the grades on it |
| 2. Drawing | Front and side at true size, with a person; openings off the axis | The drawing on a plane in Blender (`ref_tools.elevation`) |
| 3. Kit | The parts, one footprint, how they join, how deep they go | Parts side by side: no gap, one density, one origin rule |
| 4. Blockout | The whole street in grey: proportion, sight lines, light | `scene shot` from three player cameras |
| 5. Surfaces | Few materials that repeat; pixels per metre | `texture inspect`, `texture report` |
| 6. Model | The outline first; crooked at the foot, straighter above | `model inspect`, the black silhouette sheet |
| 7. Assemble | Vary, loosen, no two equal neighbours, nothing floats | `scene check`; `physics query`: the ground at the corners, a body through the door |
| 8. Tie together | Dirt, leaks, cracks over seams, small things with a story | The same camera before and after |
| 9. Light | A sun that shows the relief; the inside apart | The same camera at two hours |
| 10. Measure | Draws, triangles, memory, milliseconds per target | `scene budget`, `assets report`, `TRINO_FRAME` |

**Don't model before gate 4.** When the blockout doesn't read in grey, no texture saves it.
A drawing of the house doesn't replace it: it says nothing about the slope, the cameras or the walk
to the door. Both trials of this skill had a drawing and skipped stages 0 and 4.

## Far, edge, near (stage 1)

Detail follows what the player can see. A screen `H` lines tall with a vertical field of
view `fov` shows `H / (2 · d · tan(fov / 2))` pixels per metre at distance `d`. For 50°:

| Distance | PC, 1080 lines | 3DS and N64, 240 lines | A 2 cm joint on the PC |
|---|---|---|---|
| 1 m | 1158 px/m | 257 px/m | 23 px |
| 5 m | 232 | 51 | 5 px |
| 20 m | 58 | 13 | 1 px |
| 100 m | 12 | 2.6 | nothing |

- **Far:** under 1 or 2 pixels of relief. Flat, a texture that repeats, or vertex color.
- **Edge:** the middle is flat; what the sky is seen behind (ridge, eaves, corners,
  parapet) is modeled. Most of a town is this.
- **Near:** the player can stand against it: door frame, steps, the table. Modeled.

Grade each **surface**, not each house: the wall by the road is near, its back is far.

## Choosing, in short

The full tables, with the reasons and the consoles: `references/decisions.md`.

- **Does it break the outline, or cast a shadow you'd miss?** Geometry, or relief edges
  for a stone or brick surface. Otherwise it is texture or vertex color; the PC and the Web
  can also take a normal map and `parallax` (ADR 0122).
- **Flat, hybrid or modeled?** Per surface (#368, ADR 0124):

  | Surface | Choose | How |
  |---|---|---|
  | Where nobody looks (backs, tops out of reach, far walls) | flat | texture, normal map |
  | Where the edge is read against the sky or the ground (corners, wall tops, column sides) | hybrid | flat middle (`parallax` in the material if it wants depth) + `relief_edges` on the model (PC, Web; ADR 0124) |
  | Where the player stands against it (door frame, steps, the table) | modeled | real geometry |

  Relief edges are for hero pieces seen from about 2 m, not for a kit: a part drawn many times,
  or one made of many small blocks, multiplies its triangles (the old street's corner stone,
  440 to 88 348). Make a second model for the one piece the player passes (`docs/OLD_STREET.md`).
- **Is it longer than about 10 m?** A segment repeated, with ends. Never one 50 m wall.
- **Is it in two places?** One texture that repeats, or one model used twice. A unique
  texture is for what the player reads: a sign, a door.
- **Is it dirt?** Vertex color in the model first (free, every copy alike), then masks on the
  placed instance (`auto_masks`, `paint`) for what differs between copies, then another
  texture, then a decal (a draw each).
- **Hours** go first to the outline, then to value (light and dark), then to texture.

## What Trino does today, and what it does not

| You want | Today | Coming |
|---|---|---|
| Several materials on one house | `submeshes = true`: up to 8 parts, **one texture and one draw each** | — |
| Normal, roughness, occlusion maps | `maps:` in a material (PC and Web, ADR 0121). The consoles draw the color; `bake_light` on the color sprite paints the shade in | — |
| Displaced edges | `relief_edges` on the model: the bake cuts the sharp edges and pushes them in by the material's height (ADR 0124). Thousands of triangles a model: for the edges that are read | — |
| Parallax | `parallax: (depth_mm: 40)` in a material: depth from the height, PC and Web (ADR 0122). The outline stays straight; the consoles draw it flat | — |
| Layers of plaster over brick | `layers:` in a material (or `ModelParams::layers` in code), up to 3 textures by mask or vertex weight: PC and Web; the consoles draw the base | #367 |
| Dirt, damp or moss that differs between two copies of a model | **Yes**: `auto_masks` from the surroundings and `paint` per placed instance (`cargo xtask paint fill`, the editor's brush, B); vertices only; a draw each on the PC and the Web, a model copy on a console (`scene-authoring`) | — |
| A mark over any shape | `decal: true` draws a mesh that **already lies in the surface**; nothing is projected | #373 |
| Kit parts with sockets, a kit check | `kits/<name>.kit.ron` over prefabs, `snap.<type>` empties: `cargo xtask kit check` and `kit stress`, runs along a path, the editor's Kit tab (ADR 0126) | — |
| One strip texture for borders | A trim sheet: `assets/trims/<name>.trim.ron`, `tools/blender/trim_tools.py` lays the UVs, `cargo xtask trim check` (ADR 0125) | — |
| Pixels per metre, measured | `[art] texel_density` in the manifest; `model inspect`, `texture report`, `scene budget`, `kit check` and `scene shot --view density` hold to it (ADR 0120) | — |
| Views of depth, normals, masks, overdraw, texel density in the game | Yes: `scene shot --view normals` (`--probe x,y --json` for the values; `--view density` for texels per meter against `[art]`), `TRINO_VIEW` in a window on the PC, the editor's Surface view | ADR 0119 |
| Grass, ivy, scattered plants, wind | `assets/foliage/<name>.foliage.ron` and a scene's `foliage` (`cargo xtask foliage check`, ADR 0130): instances on the PC and the Web, merged patches on the consoles, none on the base N64. The scene player, the editor and `scene shot` draw them, the editor's Play here too; a game draws a baked scene's with `BakedScene::draw_plants`, an exported one with `trino_core::foliage::draw_plants(&PLANTS)` (the editor's Export writes none: `cargo xtask scene export`), and sets the wind. A species casts only with `shadow: true` (off by default): it is sent plant by plant, out of view too, and swaying it is redrawn into the shadow map every frame, so give it to a few bushes, never a lawn (in the 60 m lawn bench at 1080p the casting bushes added nothing measurable to a frame that already had the sun's map, ADR 0130 §13) | #374 |
| Terrain | No. A ground mesh from Blender in tiles, `collision = "visual"` (stage 7); `tools/blender/ground_tools.py` levels it under a house (`conform`) and lays a road on it (ADR 0131) | #375 |
| Lighter copies for distance | `lods = { .. }` on the model makes the levels and `lod: Auto` picks them (ADR 0132); a level you make still goes in `lod`. The PC and the Web fade, the consoles switch. An impostor (`cargo xtask impostor`) | — |
| Far houses merged | No. Draws of one mesh in one state already share a call on the PC and the Web | #378 |
| Rooms hidden behind a closed door | Cells and portals: an exterior cell for the street and `Portal(open: false, ..)` (ADR 0133; `scene-authoring`) | — |
| Sun shadows over a whole street | One map over `shadows.distance` (40 m unless set); planar on the 3DS, blobs on the N64 | #379 |

## The loop

These name the engine's own content, so they run as written in its folder:

```sh
cargo xtask scene check scenes/camp.scene.ron
cargo xtask scene shot scenes/camp.scene.ron --camera lookout/eye --out target/shots/pc.png
cargo xtask scene shot scenes/camp.scene.ron --camera lookout/eye --platform n64 --out target/shots/n64.png
cargo xtask scene budget scenes/camp.scene.ron
cargo xtask model inspect models/pillar
cargo xtask model shot models/pillar --view front,side,three_quarter,top --out target/shots/pillar.png
cargo xtask texture report --platform pc
```

- **Cameras are entities** (`camera: Some((fov: 50.0))`), one per place a player stands,
  named in the scene: `street`, `door`, `inside`, `plan`. The same cameras photograph every
  stage, so two pictures can be compared.
- **Look at every picture you make**, at full size, with `references/review.md` open. A
  command that says `ok` has checked names and files, not beauty: `scene check` is silent
  about a house in the air and a camera under the ground.
- **Change one thing between two pictures.** Otherwise you don't know what helped.
- **Ask a person** at gates 2 and 4 when there is one: a drawing is cheap to change.

## Consoles from the first day

One scene, reduced by `platforms` on its entities; never a second scene.

- **N64:** it pays per vertex and per draw, and a draw its RSP can't take costs the CPU much
  more. `scene budget` says which and why (stage 10 has the cures); `model inspect` prices a model as if
  the CPU drew it: 19.4 ms for the cottage of `cottage.py`, 8.4 ms for its light version, which
  keeps the outline and the door. The whole scene with that one takes 4.5 ms. A texture has 4 KB, 2 KB for a `CI4`/`CI8` one.
- **3DS:** every textured mesh is transformed by the CPU. What is far goes without a texture.
- **Both:** the roof's outline and two values of light and dark carry the place. If the N64
  shot doesn't read as the same street, the blockout was wrong, not the console.

## What failed before (keep adding)

- **The house floated and nothing said so.** The camera was under the slope: the ground is
  culled from below. Ask the ground its height first: `physics query --drop` (stage 7).
- **The player fell through the floor, and every gate had passed.** The house was a model with no
  collider. A body dropped inside and one pushed through the door are part of stage 7 now.
- **The door hung 1.5 m over the ground.** On a slope the floor is level with the highest corner.
  Decide where the door looks in the drawing, not at the end (stage 7).
- **Light came through the joints** of parts that bend (`age`) and are cut at different places.
  Overlap them by 2 to 4 cm (stage 6).
- **No shadow on the N64, and the budget counted one.** The ground was a slope (stage 9).
- **The silhouette sheet showed a tower.** The foundation was in the picture. Judge the
  outline from the floor up.
- **A leak on a crooked wall vanished.** A flat quad was inside the wall, which bends by more
  than the 2 cm a decal covers on the PC. Cut the mark from the wall's own faces (stage 8).
  The N64's light version is another wall: it needs its own marks, or none.
- **The door was on the wrong side.** `mirror_x = true` in `[models.*]`, or the model is drawn
  mirrored.
- **A beam stayed straight on a wall that bent,** and `model inspect` called it slivers: its
  only vertices were at its ends. What lies on a bent wall is cut as often as the wall.
- **Two houses from one prefab shared a room's door** (#360, fixed by ADR 0133): a portal now
  looks for its cell in its own prefab instance first, and `scene check` warns of a name that
  fits two. Read that warning.
