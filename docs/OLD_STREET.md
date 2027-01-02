# The old street

A crooked street in an old town: seven houses made from one kit of parts on a 15° slope, 30 m of
cobbles, a room behind a door. It is the yardstick of the environment art work (epic #381, issue
[#361](https://github.com/vitorjordao/Trino/issues/361)): the same six cameras are photographed
as each feature lands, and this page keeps the pictures, the numbers and what hurt. The rules the
scene keeps are in [ADR 0118](adr/0118-old-street.md).

**This is the baseline:** the engine of 2027-01-01, before any feature of the epic. One color
texture per material, vertex colors, no normal maps, no decals, no levels of detail, nothing
merged.

## See it

```sh
# every picture of this page, into target/evidence/old-street/
cargo test -p xtask --test old_street_shots pictures -- --ignored --nocapture
# one or two while working, at any size
TRINO_STREET=pc:street,wall TRINO_STREET_SIZE=960x540 \
  cargo test -p xtask --test old_street_shots pictures -- --ignored --nocapture
# the frame's time at 1080p High (run it alone on the machine)
cargo test -p xtask --test old_street_shots numbers -- --ignored --nocapture
# what the street adds to a clean bake: CPU time and bytes, PC and Web (minutes of CPU)
cargo test -p xtask --test old_street_shots bake_cost -- --ignored --nocapture
```

This page's own pictures come from the first command's, with ImageMagick 7:

```sh
cd target/evidence/old-street && M=../../../docs/media/old-street
for c in street wall roof threshold inside birdseye; do
  magick pc_$c.png -strip -quality 86 -sampling-factor 4:4:4 $M/pc_$c.jpg
done
magick montage 3ds_{street,roof,birdseye,threshold,inside,wall}.png \
  -filter point -resize 400x240 -tile 3x -geometry 400x240+3+3 row_3ds.png
magick montage n64_{street,roof,birdseye,threshold,inside,wall}.png \
  -filter point -tile 3x -geometry 400x300+3+3 row_n64.png
magick row_3ds.png row_n64.png -append -strip -quality 88 $M/consoles.jpg
```

The pictures and the goldens are blessed once per wave of the epic, by whoever merges it
([ADR 0118](adr/0118-old-street.md) §6).

`TRINO_SCENE=scenes/old-street.scene.ron` does not show the street today: the scene player uploads the
boot assets and never asks for the groups of the scene's `requires` (read in the code, 2027-01-01).

## Walk it

```sh
TRINO_GAME=old-street cargo run -p trino-app-pc
```

The left stick (WASD) walks, the right stick or L and R turn the camera, A (Z) opens and shuts house
A's door from near it. `examples/old-street` is the game; it depends on `trino-core` only.

- **What is simulated** is in the crate, so a recording ends on one hash on every target, with or
  without assets: the walk's colliders (`scenes/walk-street.scene.ron`, exported to
  `src/walk_gen.rs`), the ground mesh cut from the drawn cobbles (`src/ground.tcol`,
  `tests/ground.rs` rewrites it), the door (`Door::step`) and a `CharacterController`.
- **What is drawn** is the street's own scene, compiled in on every target (`scene export`:
  `src/street_pc.rs`, and the consoles' light copy `src/street_n64.rs`; `tests/codegen.rs` fails
  when either is stale). A baked scene has to be `'static`, so it could not sit in the street's
  asset group, and in `boot` it would need models that only that group holds. Its cells and
  portals stream the room's group (`CellGroups::stream_at`), its door's leaves (`leaf:doorway`)
  are swung 96 degrees by the game, and its stand-in fills the doorway while the room loads.
- **The room has its own light**, as a game would do it: its cell's `environment` (here the
  exposure) blends in across the doorway, its lamps (the fire, the candle, the lantern) light it,
  and with the eye inside the sun comes in only as far as the door is open. The sun has one shadow map, which leaks a line at the foot of a thin leaf: with a 5 cm
  leaf, nothing at a shadow distance of 12 m, 37 pixels at 20 m, 369 at 40 m and 1023 at the
  street's 60 m ([ADR 0133](adr/0133-house-interiors.md), light at a shut door). Cascades (#379) are
  what will hold it at 60 m.
- **`walk.trec`** is the waypoint bot's walk (`src/bot.rs`): up the cobbles, up the steps, in through
  the door, back out, the door shut, back to the start. `tests/walk.rs` checks every frame that the
  body is in no wall and under no floor, `xtask/tests/old_street_walk.rs` replays it with no window
  (pictures in `target/evidence/old-street-walk`), and `cargo xtask replay run
  examples/old-street/walk.trec --platform pc|n64|web` replays it on a target.
  `TRINO_BLESS=1 cargo test -p old-street --test walk` records it again.
- **On the consoles** the walk is its own build, not a step of castle64's: the base N64's self-test
  has no heap for the street. `TRINO_N64_GAME=old-street cargo xtask build n64` (and
  `TRINO_3DS_GAME=old-street ... build 3ds`) makes it. In ares the recording ends on the PC's hash
  (896 frames, 30 hashes checked), with and without the Expansion Pak. The frame is slow there
  (about 260 ms estimated), so the replay prints `TRINO_PROGRESS` every 60 frames (a hang still reads
  as silence) and `replay run` raises the whole-run limit for this game. castle64's ROM takes the
  mesh-floor fix (576 bytes of code) and the progress line.

## Pictures

### PC, 1280×720, High

| | |
|---|---|
| ![street](media/old-street/pc_street.jpg) `street` | ![wall](media/old-street/pc_wall.jpg) `wall` |
| ![roof](media/old-street/pc_roof.jpg) `roof` | ![threshold](media/old-street/pc_threshold.jpg) `threshold` |
| ![inside](media/old-street/pc_inside.jpg) `inside` | ![birdseye](media/old-street/pc_birdseye.jpg) `birdseye` |

### The 3DS look (top) and the N64 look (bottom)

The PC renderer's console profiles, not ares or Azahar frames. Two rows each: `street`, `roof`,
`birdseye`; `threshold`, `inside`, `wall`.

![consoles](media/old-street/consoles.jpg)

On the consoles too, house A's doorway is an opening: their light copy of the house is cut round
it, with a leaf model that wears the painted door and a light room behind (next section).

## House A's doorway (issue #377)

The street is a cell of its own (`exterior: true`), the room another, and the portal `doorway`
joins them, shut (`open: false`, `preload: 4.0`, `limit: 2.0`, `stand_in: true` with a black
`street_door_dark`). The leaf is tagged `leaf:doorway` on both sides: the kit's `street_door_leaf`
outside and `street_door_leaf_in` in the room; the consoles draw `street_door_low` for both, and
hide all four while the door is open. The room has its own walls (`street_room_walls`: plaster
2 cm inside the stone, the doorway's reveal, cut stone round it and round both windows), and what
only it draws is in the asset group `old_street_room`, which its cell streams. Each room wall has
a second face that looks out, or the shadow map, which takes a face from the side it looks to,
would let the sun in while the street is not drawn; a hidden lid over the ceiling stops the low
sun at the boards' edges. Its one setting is
`environment: (exposure: 0.25)`.

The engine moves no leaf: the scene player and the editor hide a door's leaves as it opens. These
pictures swing the street's leaf 96 degrees into the room, as a game would (`old_street_shots`).

House A's two ground floor windows are leaded glass, not openings:
nothing is seen through them, so they have no portal. The other houses' doors are shut models.

`scene budget`, from the scene's `street`, `threshold` and `inside` cameras, the door shut and open
("models" is what the scene asks for before culling and instancing):

| Camera, door | PC and Web: models / triangles | N64: draws / triangles | 3DS: draws / triangles |
|---|---|---|---|
| `street`, shut | 1,491 / 124,712 | 45 / 3,839 | 45 / 4,126 |
| `street`, open | 1,558 / 131,568 | 49 / 3,993 | 49 / 4,280 |
| `threshold`, shut | 1,491 / 27,390 | 45 / 2,741 | 45 / 2,933 |
| `threshold`, open | 1,558 / 36,194 | 49 / 3,021 | 49 / 3,204 |
| `inside`, shut | 67 / 6,828 | 4 / 179 | 4 / 214 |
| `inside`, open | 1,558 / 106,426 | 49 / 2,773 | 49 / 3,032 |

RAM (`assets report`): the room's group is 21 KB on the N64 and the 3DS; with the boot assets and
the street's group it is 402 KB of the base N64's 1.8 MB for assets, and 1.6 MB of the 3DS's 58 MB.
The two tiers of each console draw the same models.

## Numbers

Draw calls and triangles are what `old_street_shots` counts at each camera (`pictures`, `draws.md`); "asked" is
the number of draws the scene makes before culling.

| Camera | PC: asked | draw calls | triangles | 3DS: triangles | N64: triangles |
|---|---|---|---|---|---|
| `street` | 1,552 | 270 | 433,001 | 4,254 | 3,972 |
| `wall` | 1,552 | 199 | 239,778 | 3,348 | 2,979 |
| `roof` | 1,552 | 173 | 242,112 | 3,440 | 3,117 |
| `threshold` | 1,552 | 121 | 118,289 | 3,173 | 2,988 |
| `inside` | 1,552 | 330 | 384,734 | 3,015 | 2,754 |
| `birdseye` | 1,552 | 120 | 433,039 | 4,540 | 4,227 |

The consoles ask for 47 draws from every camera. On the PC the instancing of equal parts turns 1,428 drawn
pieces into 270 calls in the street view.

Frame time, PC, 1920×1080, High, the whole frame waited for (AMD Radeon integrated, RADV RENOIR, Vulkan; `numbers`):

| Camera | Mean ms | Worst ms | of it, the CPU's ms |
|---|---|---|---|
| `street` | 63.2 | 85.2 | 7.8 |
| `wall` | 33.6 | 56.8 | 5.8 |
| `roof` | 30.4 | 35.9 | 6.2 |
| `threshold` | 32.0 | 33.8 | 5.0 |
| `inside` | 31.5 | 35.8 | 7.7 |
| `birdseye` | 39.5 | 47.7 | 7.4 |

One run, with the epic's other builds paused and the desktop open. `street` came first. In a second run,
which recorded the GPU's clock, the clock rose and fell between 0.9 and 1.5 GHz, and the same frame took
30 to 39 ms of GPU with it. **With the clock up, the street view takes 36.9 ms**: 29.9 on the GPU and 6.4
on the CPU, one after the other (`inside` 30.3, `birdseye` 37.5). `numbers` prints the clock now: a time
without it says little on this kind of GPU.

Where the street's 29.9 ms of GPU go, and what each thing saves when it is switched off:

| Pass | ms | | Switched off | GPU ms saved |
|---|---|---|---|---|
| scene (4x MSAA) | 15.5 | | 4x MSAA | 12.8: 7.1 of the scene, 5.8 of the ambient occlusion |
| ambient occlusion, three passes | 9.6 | | ambient occlusion | 9.4 |
| sun shadow map | 1.7 | | the whole post stack | 6.1 |
| bloom | 1.7 | | the scene in 32 bits a pixel, not 64 | 4.2 |
| composite | 1.4 | | shadows | 2.2 |

Fog, the lamps, anisotropy and back faces are under 0.5 ms each, and the plants 1.5. **No view meets
16.6 ms**, and triangles are not the whole reason: at 96x54 pixels, where hardly more than the triangles
is left, the GPU's frame takes 3.7 ms.

The scene took the fourth row since (`post`'s `precision: Bits32`), so its GPU frame is about 4 ms shorter than
in these tables and than in the pictures above, which are older. In 32 bits the sky showed faint contours, steps of 3 to 5 of
255 where there had been 1: `grain: 0.1` (2 of 255) hides them, 0.05 did not. The grain's own time was not measured.

### Against the budgets of #361

| | Budget | Measured | |
|---|---|---|---|
| PC frame, 1080p High | 16.6 ms | 36.9 ms in `street`, 30 to 38 ms elsewhere | **missed**: the ambient occlusion under MSAA (#310) and the scene pass first (above), then #376, #378 |
| PC draw calls, street view | 300 | 270 | met, with 30 to spare; `inside` has 330 (#377) |
| PC texture memory | 128 MiB | 5.8 MiB | met |
| PC largest texture | 1024² | 1024² | met |
| WebGL2 frame, draws | 16.6 ms, 300 | not measured; 166 calls by `scene budget` | open: no browser host plays a scene |
| 3DS frame | 33 ms | not measured | open: no host, no emulator here |
| 3DS draws | 60 | 47 | met |
| 3DS textures | 256², linear memory | 256², 1.1 MB with the models | met |
| N64 frame, with the Pak | 50 ms | about 260 ms, an estimate | **missed**: #376, #378 |
| N64 draws | 60 | 47 | met |
| N64 textures | 64², 4 KB a draw | 64² CI4, 2,080 bytes | met |

What the file costs:

| | |
|---|---|
| In the repository | 12.5 MB (11.9 MiB): texture sets 9.2, models 2.7, the consoles' small textures 0.4, prefabs and scene 0.2; besides, 1.0 MB of goldens and 2.1 MB of pictures |
| On the PC | 12 textures, 6.1 MB of BC1/BC3 with their mip chains. In a bake folder 145 MB: 72.7 in loose files and 72.7 in the group's bundle, which is not compressed (ADR 0118 §4) |
| On the 3DS | 8 textures at most 256² (the 4 no console model wears are 8²), 1.1 MB with the models in RAM |
| On the N64 | the same 8 in CI4 at 64², 106 KB with the models in RAM |

The base N64 **holds** the scene: 387 KB with the boot assets, of the 1.8 MB it has for assets
(`assets report --platform n64 --tier base`). It does not draw it in time, with or without the
Expansion Pak: see below.

## The ground's round trip (for #375)

The ground is a mesh from a script (`street_ground`, 6,832 triangles: height and color from
functions of the distance along the street). One change of height, until the picture shows it:

| Step | On a quiet machine |
|---|---|
| Blender, headless, the ground alone | 1.7 and 2.2 s (1.1 s of it the script) |
| Bake, what changed | 0.4 s |
| Load the street's assets again | 0.9 s |
| **From the saved script to the picture** | **about 3.5 s** |

```sh
# after a change of a height in `ground()` of tools/blender/old_street_layout.py
time cargo xtask blender old-street --only street_ground
# it prints the bake and the load; run it once before the change, so that only the ground bakes
TRINO_STREET=pc:birdseye cargo test -p xtask --test old_street_shots pictures -- --ignored --nocapture
```

Two changes, one each way. The picture is the harness's, which starts again each time: a live reload was
not timed, because the scene player does not load this scene's group. On a machine busy with other builds
the same change took 11 s in Blender and 45 s in the bake; the bake also compressed the group's bundle then, which it no longer does.

The vertex colors of the ground are its three weights mixed to one color; `soil()` in
`old_street_layout.py` keeps the weights apart (dirt, dry grass, moss), ready for `SurfaceLayers`.

## What hurt, issue by issue

| Issue | What the street ran into |
|---|---|
| #365 surface maps | Every set has a normal, a roughness, an occlusion and a height map, and no material can read them. Stone and cobbles are flat in the light: the relief in the pictures is the photograph's own shading, and it does not follow the sun. The `wall` camera shows it most. |
| #366 parallax | At `wall`'s grazing angle the joints between stones have no depth. |
| #367 palettes | One texture per material range, so the street asks for 12 textures, and a wall with a window for several draws. Dressed stone is the plaster's texture under a tint. The five plaster colors are five materials, and the houses can't share a prefab, because `materials` belongs to the entity and a prefab's override has no such field. Layers cannot be written in a material file yet (#188). |
| #368 relief | The stones that stand out of the wall and the tiles' edges are geometry placed by hand: a stone wall with one window is 2,746 triangles. Each such stone needs a patch of the texture that holds one stone, found by eye. |
| #369 trims | Dressed corners, arches and sills have no strip to wear. |
| #370 kits | The prefabs are written by a script: 1,000 entities nobody would place by hand. Kerbs, walls and caps along a curve, their lean with the slope and the 1–2 cm of overlap that hides hairlines of sky are all in `along()` and `pose_on_slope()`. Nothing checks that two parts meet. |
| #371 building helpers | Worn edges, crooked beams and dirt in the corners are our own code in `old_street_mesh.py`. |
| #373 decals | No leak, crack or stain: the order of the issue asks for them and they wait for this. |
| #374 foliage | 210 tufts of grass, 5 ivies and 126 trees and bushes are entities of their own, placed by the script; nothing moves. Cards needed normals of a ball each to not turn black in the shade. |
| #375 ground | The round trip above. The near ground and the hills are two meshes, and the seam between them still shows a little in `birdseye`. |
| #376, #378 detail and merging | No level of detail and nothing merged: 433,001 triangles in the street view from 1,428 pieces. Only house G, far off, is a light copy (94 triangles), made by hand in the same script. The draw calls fit only because equal parts are instanced. How much of the frame this costs was not measured. |
| #377 doors | The kit's walls belong to the street, so the room needs its own front and side walls to be there with the door shut. A room's box must reach the outer face of its doorway (`scene check` says by how much). The room's opening must be a hair wider than the street's jambs, or it shows as a second frame from outside. |
| #379 shadows | One map of 2048 over 60 m: what stands farther casts nothing, and a closer limit would take the shadows out of the street view. |
| #363 density | Metres per repeat are a table in the kit (`TILE`); nobody checks what a wall gets. The PC's bake encodes the 3DS preview from the 1024 master even where the 3DS has its own 256 one: with `ETC1` on the 3DS a clean bake of the street's assets took 256 s of CPU, with `RGB565`, which the scene uses now, 26 s (`bake_cost`). |
| Scene player | It does not load the asset groups a scene requires, so a scene with its own group is empty in `TRINO_SCENE`. The walk above is a game of its own (`examples/old-street`). |
| #362 look development | `scene shot` has no MSAA, no mip chains, no cells and ignores a submesh's material, so its picture of the street is not the street. The harness exists for that reason. |
| Consoles | See below. |

### The consoles

- **The N64's frame is an estimate of 260 ms** (`scene budget --platform n64`, from the scene's
  camera: 47 draws, 3,966 triangles), against 50 ms. 39 of the 47 draws are transformed by the CPU,
  34 of them because a textured face deeper than 3 units is split there. Walls of 3 m always are.
  More RAM changes nothing. The levers: smaller far houses (#376), one light mesh per building
  (#378), or a world drawn at a smaller scale.
- **The 3DS transforms all 47 draws on the CPU** (`textured mesh`): its GPU path takes no textured
  models. No time is claimed: nothing of ours has timed it.
- **No console or browser loads the scene file**: they play it compiled in, through the walk (above).
  The console pictures here are the PC's simulation, and WebGL2 is not measured. `scene budget
  --platform web` counts 166 calls.

## Where things are

| | |
|---|---|
| The kit, the layout, the writer | `tools/blender/old_street_{mesh,kit,layout,scene,paint}.py`, run by `old_street.py` |
| Models, one per part | `assets/shared/models/old_street/`, `[models.street_*]` |
| Texture sets | `assets/shared/old_street/<set>_{color,normal,rough,ao,height}.png`; sets: stone, plaster, brick, cobbles, tiles, planks, timber (and a grass color, a leaf sheet, pictures of whole walls `low_*`) |
| Prefabs | `prefabs/old-street/`: `house-a` to `house-g`, `edges`, `retaining`, `garden`, `planting`, `yard` |

```sh
cargo xtask blender old-street                              # every model (needs Blender)
cargo xtask blender old-street --only wall_b,street_ground  # some models
cargo xtask blender old-street --layout                     # the prefabs and the scene too
cargo xtask blender old-street --paint                      # the leaves and the consoles' walls too
python3 tools/old_street_textures.py --cache <dir>   # fetch and resize the texture sets again
```

