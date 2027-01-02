---
name: environment-art
description: Build places for Trino — houses, streets, walls, ruins, rooms, a village on a hill — in stages with gates, from study and drawing to kit parts, grey blockout, models, assembly, dirt, light and measured cost on PC, Web, 3DS and N64, with the engine's tools (`scene shot --camera` and `--view`, `kit check`, `scene budget`, `model inspect`, `physics query --drop`, `texture report`, `tools/blender/ref_tools.py`). Says when to model, texture or paint a detail, what to repeat and what to make once, and how to judge your own pictures. Use for "build a house/street/village/room", "make a modular kit", "the houses look like boxes", "the wall tiles visibly", "the house floats on the slope", "dress the scene", "too many draws in the town", or before modeling any building.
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
| `references/review.py` | you have a `.glb` and want its black shape, its face sides, and the model over its drawings |

The worked example of a whole street is `scenes/old-street.scene.ron` with `docs/OLD_STREET.md`:
seven houses of one kit, six cameras, what each feature cost.

## The reference street is also a game and a gate

`scenes/old-street.scene.ron` is compiled into a game and held by tests. After you edit it:

```sh
cargo xtask scene export scenes/old-street.scene.ron examples/old-street/src/street_pc.rs
cargo xtask scene export --platform n64 scenes/old-street.scene.ron examples/old-street/src/street_n64.rs
cargo test -p xtask --test scene_codegen --test old_street_shots
```

- The walk game has its own colliders, `scenes/walk-street.scene.ron`. A house its player can
  reach gets boxes there, then `TRINO_BLESS=1 cargo test -p old-street --test codegen` writes
  `walk.tscn`, and `cargo test -p old-street` checks the walk.
- `old_street_shots` holds the goldens and the budget (300 PC draw calls at `street`, stage 10).
  Bless a moved view with `TRINO_BLESS=1`; `git checkout` the ones your house is not in.

## Before anything

1. **Which targets, which cameras.** `trino.toml` `[project] platforms` names the targets;
   the N64 is the ceiling of the design. Write down where the player stands and how near.
   (`scene check` asks for the models of those platforms only. A model with `platforms = ["pc"]`
   in a project that builds the N64 needs `platforms: (n64: Some((visible: Some(false))))` on
   its entity: it keeps its collider there. `disabled` takes the collider away too.)
2. **What there is** (table below). Maps, parallax and relief are for the PC and the Web:
   plan the N64's look beside them.
3. **Measure what is there:** `cargo xtask scene budget <scene>` and
   `cargo xtask texture report`. The same numbers at the end say what you spent.

In a project outside the engine every `cargo xtask` here is `cargo trino`, and
`tools/blender/` is in the engine's folder.

## Stages and gates

| Stage | What it decides | Gate |
|---|---|---|
| 0. Study | What makes the place *that* place, and how it stands up | One page of references: source, and what each one taught |
| 1. View | Where the player stands; each surface is **far**, **edge** or **near** | A plan seen from above with the grades on it |
| 2. Drawing | Front and side at true size, with a person; openings off the axis | The drawing on a plane in Blender (`ref_tools.elevation`) |
| 3. Kit | The parts, one footprint, how they join, how deep they go | `kit check`, `kit stress`: no gap, one density, one origin rule |
| 4. Blockout | The whole street in grey: proportion, sight lines, light | `scene shot` from three player cameras |
| 5. Surfaces | Few materials that repeat; pixels per metre | `texture report`, `scene shot --view density` |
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

- **Does it break the outline, or cast a shadow you'd miss?** Geometry. Otherwise it is
  texture or vertex color; the PC and the Web add a normal map and `parallax`.
- **Flat, hybrid or modeled?** Per surface (ADR 0124):

  | Surface | Choose | How |
  |---|---|---|
  | Where nobody looks (backs, tops out of reach, far walls) | flat | texture, normal map |
  | Where the edge is read against the sky or the ground (corners, wall tops, column sides) | hybrid | flat middle (`parallax` for depth) and an edge modeled by hand; `relief_edges` only on a few hero pieces |
  | Where the player stands against it (door frame, steps, the table) | modeled | real geometry |
- **Is it longer than about 10 m?** A segment repeated, with ends. Never one 50 m wall.
- **Is it in two places?** One texture that repeats, or one model used twice. A unique
  texture is for what the player reads: a sign, a door.
- **Is it dirt?** Vertex color in the model first (free, every copy alike), then masks on the
  placed instance (`auto_masks`, `paint`) for what differs between copies, then a projected
  decal where the shape has an edge (a leak, a crack).
- **Is it far?** `lods` first, then `proxy: Auto`. Merging is for many small, different
  pieces of one material.
- **Hours** go first to the outline, then to value (light and dark), then to texture.

## What Trino does, and what it does not

Each row's costs and limits are in `references/decisions.md`; the commands, in
`references/stages.md`.

| You want | What there is |
|---|---|
| Several surfaces on one house | `submeshes = true`: up to 8 parts, **one texture and one draw each**. Or a palette: one draw, up to 16 surfaces picked per vertex, 4 tints a draw; consoles draw each surface's mean color (ADR 0123) |
| Normal, roughness, occlusion maps | `maps:` in a material, PC and Web (ADR 0121). The consoles draw the color; `bake_light` on the color sprite paints the shade in |
| Depth inside the outline | `parallax: (depth_mm: 40)` in a material, from the height map, PC and Web (ADR 0122). The outline stays straight; the consoles draw it flat |
| A broken outline at corners | `relief_edges` on the model (ADR 0124): the bake cuts sharp edges and pushes them in. For a few hero pieces seen from about 2 m, never a kit: a part of many small blocks multiplies (the old street's corner stone, 440 to 88 348 triangles at `divisions = 3`). Make a second model for the one piece the player passes, as house A's front corners do. Consoles have none unless named. A shader shell on the edges is **not built** (ADR 0124 leaves it open) |
| Layers of plaster over brick | `layers:` in a material, by a mask or vertex weight: PC and Web; the consoles draw the base |
| Dirt, damp or moss that differs between two copies | `auto_masks` from the surroundings and `paint` per placed instance (ADR 0128): `cargo xtask paint`, the editor's brush (B). Vertices only; a draw each on the PC and the Web, a model copy on a console |
| A mark with its own shape (leak, crack, poster) | A projected decal: an entity with `decal:`, cut onto `static` geometry at the bake, on every target (ADR 0129). The N64 can take it as `Burn` (vertex colors) |
| Kit parts with sockets | `kits/<name>.kit.ron` over prefabs: `kit check`, `kit stress`, runs along a path, the editor's Kit tab (ADR 0126) |
| One strip texture for borders | A trim sheet, `assets/trims/<name>.trim.ron`, `tools/blender/trim_tools.py`, `trim check` (ADR 0125) |
| Pixels per metre, measured | `[art] texel_density` in the manifest (ADR 0120) |
| Looking at depth, normals, masks, density, overdraw | `scene shot --view <name>`, `TRINO_VIEW` in a PC window, the editor's Surface view (ADR 0119) |
| Grass, ivy, plants, wind | `assets/foliage/*.foliage.ron` and a scene's `foliage` (ADR 0130). PC and Web draw each plant; consoles merged patches, none on the base N64, and the engine's four plants grow on no console. Wind: `environment.wind`, PC and Web. A lawn is also painted by hand (`foliage paint`, the editor's brush). A game draws a baked scene's plants with `BakedScene::draw_plants`, exported code with `PLANTS` and `foliage::draw_plants` |
| Terrain | **No**, and undecided: it is the owner's call (ADR 0131). The ground is a mesh from Blender in tiles, `collision = "visual"`; `ground_tools.py` levels it under a house and lays a road on it |
| Lighter copies for distance | `lods = { levels = 3 }` on the model, `lod: Auto` on the entity (ADR 0132). The PC and the Web fade, consoles switch. Impostors: `cargo xtask impostor` |
| Far houses, many small pieces | `static: true` merges at the bake, `proxy: Auto` stands for a building seen from afar, decided per platform by cost (ADR 0134). Merging earns little on the PC |
| A room behind a door | An exterior cell for the street, `Portal(open: false, ..)`, leaves tagged `leaf:<portal>` (ADR 0133). The game moves the leaf |
| Sun shadows over a whole street | `shadows: Some((distance: 60.0, cascades: 3))`, PC and Web (ADR 0135). The 3DS casts planar shadows, the N64 blobs |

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
cargo xtask scene shot scenes/old-street.scene.ron --camera wall --view density --out target/shots/density.png
cargo xtask kit check old_town
cargo xtask scene budget scenes/old-street.scene.ron --platform n64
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
- **A console drops by itself** normal maps, parallax, relief edges, cascades and the
  engine's plants. Decide what carries the detail there (`decisions.md`, last table).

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
- **A leak on a crooked wall vanished.** A flat quad was inside the wall. Use a projected
  decal: it is cut from the wall's own triangles, and again from the N64's light wall (stage 8).
- **The door was on the wrong side.** `mirror_x = true` in `[models.*]`, or the model is drawn
  mirrored.
- **A beam stayed straight on a wall that bent,** and `model inspect` called it slivers: its
  only vertices were at its ends. What lies on a bent wall is cut as often as the wall.
- **Two houses from one prefab shared a room's door** (#360, fixed by ADR 0133): a portal now
  looks for its cell in its own prefab instance first, and `scene check` warns of a name that
  fits two. Read that warning.
- **A room stayed loaded for ever.** A house with an always-open door shared its asset group with
  another house's room: the open portal kept the group wanted. Each room that streams has a group
  of its own; a room behind a door that never shuts goes in the street's group.
