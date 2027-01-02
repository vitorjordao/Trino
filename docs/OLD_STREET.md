# The old street

A crooked street in an old town: seven houses made from one kit of parts on a 15° slope, 30 m of
cobbles, a room behind a door. It is the yardstick of the environment art work (epic #381, issue
[#361](https://github.com/vitorjordao/Trino/issues/361)): the same six cameras are photographed
as each feature lands, and this page keeps the pictures, the numbers and what hurt. The rules the
scene keeps are in [ADR 0118](adr/0118-old-street.md).

**The baseline** is the engine of 2027-01-01, before any feature of the epic: one color texture
per material, vertex colors, no normal maps, no decals, no levels of detail. Its pictures are kept,
smaller, in `docs/media/old-street/baseline/`, and its numbers as the first column of every table.
Since then the street took surface maps (#365), levels of detail (#376), a trim sheet (#369),
kit parts and runs (#370), house A's doorway (#377), projected decals (#373), broken edges on
house A's two front corners (#368), a cheaper light (cascades, AO Low, a 1024 sun map) and a
lawn in a light wind (#374).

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

`TRINO_SCENE=scenes/old-street.scene.ron` plays the scene: the scene player loads the groups of the
scene's `requires`.

## Walk it

```sh
TRINO_GAME=old-street cargo run -p trino-app-pc
```

The left stick (WASD) walks, the right stick or L and R turn the camera, A (Z) opens and shuts house
A's door from near it. `examples/old-street` is the game; it depends on `trino-core` only.

![a grey robot opens house A's door, walks into the room, comes back out and walks down the street](media/old-street/walk.gif)

The clip is 8 s of `walk.trec` on the PC's native profile at High (frames 312 to 791 of 896, at 12 a
second), 288 pixels wide and shown at 640: with the camera moving, a wider one does not fit 2.5 MB.
It is remade with ffmpeg:

```sh
cargo xtask headless run --game old-street --replay examples/old-street/walk.trec --video target/walk-clip
ffmpeg -y -framerate 60 -start_number 312 -i target/walk-clip/frame_%06d.png -vf \
  "trim=end_frame=480,fps=12,crop=640:360:0:60,hqdn3d=6:4:8:6,scale=288:162:flags=lanczos,split[a][b];[a]palettegen=max_colors=96:stats_mode=full[p];[b][p]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle" \
  docs/media/old-street/walk.gif
```

- **What is simulated** is in the crate, so a recording ends on one hash on every target, with or
  without assets: the walk's colliders (`scenes/walk-street.scene.ron`, baked to
  `src/walk.tscn`), the ground mesh cut from the drawn cobbles (`src/ground.tcol`,
  `tests/ground.rs` rewrites it), the door (`Door::step`) and a `CharacterController`.
- **Two floors.** The scene has colliders of its own (the `walk-ground` mesh and the room's
  `floor-solid`) for physics queries. The walk does not stand on them: it keeps its floor compiled
  in, because a simulation that waits for a group to load starts on another frame on each target and
  ends on another hash. `tests/floors.rs` holds the two within 2 cm along the recorded walk (1.0 cm
  at worst), except on the house's steps, where the scene has no collider, so an edit of the street
  that moves one and not the other is caught. Both are cut from what is drawn: the walk's floor is
  within 0.7 cm of it under a walker (`tests/surface.rs`), and `walk-ground` within 1.1 cm.
- **What is drawn** is the street's own scene, compiled in on every target (`scene export`:
  `src/street_pc.rs`, and the consoles' light copy `src/street_n64.rs`; `xtask/tests/scene_codegen.rs` fails
  when either is stale). A baked scene has to be `'static`, so it could not sit in the street's
  asset group, and in `boot` it would need models that only that group holds. Its cells and
  portals stream the room's group (`CellGroups::stream_at`), its door's leaves (`leaf:doorway`)
  are swung 96 degrees by the game, and its stand-in fills the doorway while the room loads.
- **The grass** is the scene's lawn (`assets/foliage/street.foliage.ron` over `models/street_lawn`,
  pieces of the drawn ground). The PC and the Web game copies its blob out of the street's group
  and draws it in the scene's wind, at the quality preset's density and distances
  (`draw_street`; `Shown::plants`). The consoles have no grass there: the engine's tuft has no
  console model, so the export's `PLANTS` names no blob.
- **Nothing is compiled while you walk.** As its group loads, the game asks the renderer for what
  the street is drawn with (`warm_up`: its light, its sun cascades, its post stack, and its
  surfaces by name, as a renderer builds only the kinds it has seen). Without it the first frame
  of the street built 13 pipelines. A headless run skips it: its pictures must not depend on how
  fast a machine compiles.
- **The room has its own light**, as a game would do it: its cell's `environment` (here the
  exposure) blends in across the doorway, its lamps (the fire, the candle, the lantern) light it,
  and with the eye inside the sun comes in only as far as the door is open. One sun map leaks a
  line at the foot of a thin leaf: with a 5 cm leaf, nothing at a shadow distance of 12 m, 37
  pixels at 20 m, 369 at 40 m and 1023 at the street's 60 m. Three cascades hold it at 60 m
  ([ADR 0133](adr/0133-house-interiors.md), light at a shut door).
- **`walk.trec`** is the waypoint bot's walk (`src/bot.rs`): up the cobbles, up the steps, in through
  the door, back out, the door shut, back to the start. `tests/walk.rs` checks every frame that the
  body is in no wall and under no floor, `xtask/tests/old_street_walk.rs` replays it with no window
  (pictures in `target/evidence/old-street-walk`), and `cargo xtask replay run
  examples/old-street/walk.trec --platform pc|n64|web` replays it on a target.
  `TRINO_BLESS=1 cargo test -p old-street --test walk` records it again.
- **On the consoles** the walk is its own build, not a step of castle64's: the base N64's self-test
  has no heap for the street. `TRINO_N64_GAME=old-street cargo xtask build n64` (and
  `TRINO_3DS_GAME=old-street ... build 3ds`) makes it. In ares the recording ends on the PC's hash
  (896 frames, 30 hashes checked), with and without the Expansion Pak. The frame is the slow part there
  (53.2 ms mean with the Expansion Pak, [below](#the-walk-timed-on-each-target-2027-01-02)), so the walk prints `TRINO_PROGRESS` every 60 frames (a hang still reads
  as silence) and `replay run` raises the whole-run limit for this game. castle64's ROM takes only
  the mesh-floor fix (576 bytes of code).

## Pictures

### PC, 1280×720, High

| Camera | Baseline | Now |
|---|---|---|
| `street` | ![baseline](media/old-street/baseline/pc_street.jpg) | ![street](media/old-street/pc_street.jpg) |
| `wall` | ![baseline](media/old-street/baseline/pc_wall.jpg) | ![wall](media/old-street/pc_wall.jpg) |
| `roof` | ![baseline](media/old-street/baseline/pc_roof.jpg) | ![roof](media/old-street/pc_roof.jpg) |
| `threshold` | ![baseline](media/old-street/baseline/pc_threshold.jpg) | ![threshold](media/old-street/pc_threshold.jpg) |
| `inside` | ![baseline](media/old-street/baseline/pc_inside.jpg) | ![inside](media/old-street/pc_inside.jpg) |
| `birdseye` | ![baseline](media/old-street/baseline/pc_birdseye.jpg) | ![birdseye](media/old-street/pc_birdseye.jpg) |

### The 3DS look (top) and the N64 look (bottom)

The PC renderer's console profiles, not ares or Azahar frames. Two rows each: `street`, `roof`,
`birdseye`; `threshold`, `inside`, `wall`.

![consoles](media/old-street/consoles.jpg)

The baseline's: ![baseline](media/old-street/baseline/consoles.jpg)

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

The scene as it was first built, the baseline; what each step of the work changed is under
"What each step cost".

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

| | Budget | Measured at the start | | Before wave A | After wave A |
|---|---|---|---|---|---|
| PC frame, 1080p High | 16.6 ms | 36.9 ms in `street`, 30 to 38 ms elsewhere | **missed**: the ambient occlusion under MSAA (#310) and the scene pass first (above), then #376, #378 | GPU 19.5 ms at `street` and `threshold`, 16.6 at `wall`, 16.8 at `inside`; CPU 6 to 8 | At wave 5: GPU 18.9 ms at `street`, 16.5 `wall`, 16.3 `threshold`, 15.8 `inside`; CPU 5.6 to 7.6. **Over at `street`**, by 2.3 ms (below, #450) |
| PC draw calls, street view | 300 | 270 | met, with 30 to spare; `inside` has 330 (#377) | 323, over by 23; `inside` 389 (#378) | 286, met; `inside` 361 (#377). With the lawn and the marks that march the stone: 296 and 367 |
| PC texture memory | 128 MiB | 5.8 MiB | met | 8.9 MiB, met | 14.6 MiB, met |
| PC largest texture | 1024² | 1024² | met | 1024², met | 1024², met |
| WebGL2 frame, draws | 16.6 ms, 300 | not measured; 166 calls by `scene budget` | at the start, no browser host played a scene | not measured | the walk, Medium: 10.8 ms mean, 18.4 p95; 348 GL draw calls: **missed** at p95 by 1.8 ms and by 48 calls (below, #450) |
| 3DS frame | 33 ms | not measured | at the start, no host and no emulator | not measured | the walk in Azahar, before the light street's rebuild: frames 27.2 ms mean, 33.5 p95 (CPU 17.8 and 22.8): met but for the p95 presented frame (below, #450) |
| 3DS draws | 60 | 47 | met | 45, met | 33 on the PC's 3DS look, met |
| 3DS textures | 256², linear memory | 256², 1.1 MB with the models | met | unchanged | unchanged |
| N64 frame, with the Pak | 50 ms | about 260 ms, an estimate | **missed**: #376, #378 | not estimated again | the walk in ares: 53.2 ms mean, 67.0 p95: **missed** by 3.2 ms (below, #450) |
| N64 draws | 60 | 47 | met | 45, met | 45 on the PC's N64 look, met |
| N64 textures | 64², 4 KB a draw | 64² CI4, 2,080 bytes | met | unchanged | unchanged |

### The walk, timed on each target (2027-01-02)

The walk (`examples/old-street`, the recording `walk.trec`, 896 frames, the same final hash on every
target) replayed on each console and in the browser. The N64's and the 3DS's times are **emulated**: ares
does not time the RDP, and Azahar runs the New and the old 3DS at the same speed, so an old 3DS would be
slower. The web times are from Chromium (headless) on the reference integrated GPU (AMD Radeon, RADV),
on a 1920×1080 canvas. The N64's row is on the rebuilt light street (#361, wave A); the 3DS and WebGPU
ones were taken before it, and not again since; the WebGL2 ones are of the walk with its lawn.

| Target | Budget | Frame, mean | p95 | |
|---|---|---|---|---|
| N64 with the Pak (ares), frames 61 on, 4 code layouts | 50 ms | 53.2 ms | 67.0 ms | **missed** by 3.2 ms |
| 3DS, New and old (Azahar, GPU timings), CPU | 33 ms | 17.8 ms | 22.8 ms | met |
| 3DS, the presented frame | 33 ms | 27.2 ms | 33.5 ms | mean met; p95 is two screen refreshes (33.4 ms) |
| WebGL2, Medium | 16.6 ms | 10.8 ms | 18.4 ms | mean met, **p95 missed** by 1.8 ms |
| WebGL2, High | 16.6 ms | 11.2 ms | 19.2 ms | |
| WebGPU, Medium | — | 11.0 ms | 22.3 ms | |
| WebGPU, High | — | 11.4 ms | 23.9 ms | |

- **N64.** The CPU takes the frame. From 280 ms on the first walk to 53.2, the same recording and hash
  (frames 61 on, with the Pak; on the earlier tree the Pak made no difference, 53.7 against 53.9):

  | Step | Mean | p95 |
  |---|---|---|
  | as first measured | 280 ms | 346 ms |
  | the world drawn at 1/4 (`DRAW_SCALE`, `src/scale.rs`): textured edges under 3 units, so the RSP takes them | 85.8 | 97.7 |
  | materials without a texture wear a white one; UVs under 32 repeats; the far land from 128 to 32 triangles | 69.6 | 84.2 |
  | a submesh's RSP band check reads its own vertices (engine) | 67.9 | 81.0 |
  | the far land a flat band on the N64, the house sides no camera sees left out, one ground column less | 54.2 | 65.8 |
  | the RSP's draws ordered by texture (engine): 21.6 to 10.7 uploads a frame | 53.2 | 65.0 |
  | as committed (another code layout: under 1 ms is not a difference) | 53.7 | 65.1 |
  | the same walk and pictures on the merged tree of 2027-01-02, mean over 4 code layouts (54.6 to 56.6) | 55.4 | 67.6 |
  | textured draws moved from the memo (engine, ADR 0018 §7), mean over the same 4 layouts (52.1 to 54.1) | 53.0 | 66.6 |
  | the same code on the rebuilt light street (wave A), same 4 layouts (51.1 to 53.8) | 52.7 | 66.8 |
  | the collision mesh's records read in one checked step (engine), the camera once a frame (51.8 to 54.7) | 53.4 | 67.3 |
  | the same on the tree with the lawn and the warm-up, which the N64 does not draw (51.6 to 54.5) | 53.2 | 67.0 |

  The mesh and camera step took the update from 5.66 to 5.26 ms (p95 12.0 to 11.1), with pictures byte-identical,
  the same hash and the same draws. **The frame's mean did not follow**: it measured 0.6 ms more, in the
  CPU T&L and submit stages (1.2 ms more), whose code did not change. The same with the no-op function of
  `perf ab --control` on both sides (52.9 before, 53.6 after). One half at a time: the camera alone 52.6
  (the update as before), the mesh alone 53.6. The likely cause is where the linker puts the renderer
  once the physics code is 400 bytes shorter; that was not proven.

  What the CPU drew at 1/4, before and after the content changes (means a frame from frame 61, an
  instrumented build, so the times run high):

  | Why not on the RSP | Draws | Triangles in | ms | | Draws | Triangles in | ms |
  |---|---|---|---|---|---|---|---|
  | near plane (`NearPlane`) | 6.7 | 296 | 18.7 | | 5.3 | 132 | 6.7 |
  | clip band (`ClipBand`) | 7.1 | 194 | 12.0 | | 7.1 | 176 | 11.3 |
  | material without a texture | 2.9 | 132 | 7.5 | | 0 | 0 | 0 |
  | UVs past 32 repeats (`street_low_5`) | 1.7 | 41 | 1.2 | | 0 | 0 | 0 |
  | off screen (culled whole) | 10.2 | 0 | 0.5 | | 10.8 | 0 | 0.6 |
  | sorting and submitting the CPU's triangles | | 443 sorted | 3.5 + 17.4 | | | 104 | 0.9 + 5.1 |

  The far land alone was one `NearPlane` draw of 10.7 ms, split for fog into 260 triangles that were most of
  the submitting. Now the most expensive are house A's four materials across the clip band (2.3 draws, 3.9 ms) and the street's
  stretches near the camera (`street_low_1` and `_2`, about 5.5 ms).

  Where the frame went before the memo change (a timed build of 53.7 ms, 57 ms a frame): the simulation 4.5 (p95 of the whole update 11), the
  streaming and the camera 0.9, the wait for a buffer and the far band 3.5, the street's 49 nodes 36.5, the
  body 1.4, the flush and present 11 (sorting 0.8, submitting 7, the frame's end 1.4). The RSP draws 23
  commands a frame and rebuilt nearly all of them. A textured command whose draw only moved is now moved
  from the memo (5.7 of 15.9 textured rebuilds a frame, the pictures byte-identical); the camera turns on
  59% of the frames, and then every command is built again.

  The simulation is the controller against the street's collision mesh: two thirds of the update's samples
  are its queries. Decoding the mesh blob was 28% of the update (a call and four bounds checks a word); a
  node, a vertex and a triangle are now each read with one check, and the three readers are 6% (BACKLOG).

  ![the walk on the N64, frames 120, 300, 500, 700 and 880: before the content changes (top) and after](media/old-street/n64_walk.jpg)

  The top row is the walk at 1/4 before the content changes, the bottom one after them (ares frames; at
  most 1.9% of the pixels differ past 16/255). Cutting the meshes in tiles does not help: 3 m edges in 9 m
  tiles made 196 draws and 188 ms at 1/4. A camera snapped to a grid left the memo as it was (textured commands were then not moved). Not done:
  BACKLOG. There is no N64 golden frame of the walk; CI replays its hashes.
- **The base N64** draws the walk as fast. At its peak 1.0 MB of the 2.72 MB heap is free (boot assets 475 KB,
  the stack 44 KB of 64). The content, the band and the two engine changes add about 1 KB of image.
- **3DS.** All 47 draws a frame (at most 49) go through the CPU T&L (`textured mesh`, and the skinned
  robot), 1,750 triangles a frame; the GPU takes 1.0 ms. The frame waits for the screen, so a CPU frame
  past 33 ms shows 50 ms later: 16 of the 835 measured frames. The N64 work's content changes, which its
  light models share (the far land's 32 triangles, the white material, the house sides left out, one
  ground column less), took it from 3,100 CPU triangles, 27.5 ms of CPU mean (33.9 p95) and a presented
  frame of 34.7 (50.1). The next lever is the PICA200 path for textured meshes.
- **Web.** The WebGL2 rows are two rounds (High one) of a release build of the walk with its lawn;
  the frame callback takes 10.5 ms of the 10.8 at Medium. The same build with the 210 tufts the lawn
  replaced measured 10.7 ms mean, 18.6 p95 and 343 calls: the lawn costs nothing that can be told
  from the spread between rounds (p95 17.8 to 19.0). Draw calls are every `draw*` call of every pass
  (the shadow map's too): 348 mean, 390 p95 on WebGL2 Medium (336 and 467 at High); `scene budget`
  counts 166 for the camera's pass. Waiting for the GPU after every frame (CPU, then GPU, with no
  overlap), before the street's wave A, a Medium frame was 25.8 ms mean, 34.4 p95: the worst case,
  not what a player sees. WebGPU's p95 is higher than WebGL2's; why was not measured.

What the file costs:

| | |
|---|---|
| In the repository | 13.6 MB (13.0 MiB): texture sets 9.7, models 3.1, the consoles' small textures 0.3, prefabs, scene and kit 0.3, the Blender scripts 0.2; besides, the goldens and pictures |
| On the PC, at the start | 12 textures, 6.1 MB of BC1/BC3 with their mip chains (14.6 MiB with the maps since). In a bake folder 145 MB: 72.7 in loose files and 72.7 in the group's bundle, which is not compressed (ADR 0118 §4) |
| On the 3DS | 8 textures at most 256² (the 4 no console model wears are 8²), 1.1 MB with the models in RAM |
| On the N64 | the same 8 in CI4 at 64² and a white 4², 106 KB with the models in RAM |

The base N64 **holds** the scene: 387 KB with the boot assets (402 with the room's group), of the 1.8 MB it has for assets
(`assets report --platform n64 --tier base`). The walk draws at about 53 ms a frame, with or without the
Expansion Pak: see above.

## What each step cost

One run, alone on the machine, High at 1920x1080 on the Radeon integrated GPU
(RADV RENOIR): the content of each step of the work, on today's engine, the steps alternated in
each of 5 rounds, each round's median of 16 frames. A GPU time is the mean over the rounds of that
median; the CPU's is the draw calls' recording. The door is open at `threshold` and `inside`. The
GPU's clock moved by itself (0.7 to 1.9 GHz as read once a round), so differences under about
1 ms say little.

| `street` | draws | triangles | textures MiB | CPU ms | GPU ms, mean (min to max) | scene | sun map | AO | bloom + composite |
|---|---|---|---|---|---|---|---|---|---|
| before (9fc8bc68) | 270 | 433,001 | 5.8 | 7.3 | 20.6 (20.5 to 20.7) | 13.2 | 1.9 | 3.7 | 1.7 |
| + surface maps (#365) | 270 | 433,001 | 8.4 | 7.7 | 22.5 (22.0 to 23.5) | 15.0 | 1.9 | 3.8 | 1.7 |
| + levels of detail (#376) | 345 | 272,493 | 8.4 | 8.2 | 20.3 (20.2 to 20.6) | 13.3 | 1.6 | 3.7 | 1.7 |
| + trim sheet (#369) | 345 | 271,773 | 8.9 | 8.0 | 20.3 (20.0 to 21.0) | 13.3 | 1.5 | 3.7 | 1.7 |
| + kit and runs (#370) | 341 | 270,335 | 8.9 | 7.9 | 20.2 (19.9 to 20.9) | 13.1 | 1.5 | 3.8 | 1.7 |
| + the doorway (#377) | 323 | 259,991 | 8.9 | 7.6 | 19.6 (19.2 to 19.9) | 12.6 | 1.5 | 3.8 | 1.7 |
| **now** | 323 | 260,035 | 8.9 | 7.9 | 19.5 (19.3 to 20.0) | 12.4 | 1.6 | 3.7 | 1.7 |
| now, without the maps | 323 | 260,035 | 8.9 | 7.3 | 19.0 (18.1 to 20.6) | 11.9 | 1.5 | 3.8 | 1.8 |
| now, without the levels | 320 | 353,485 | 8.9 | 7.9 | 20.7 (20.3 to 21.1) | 13.5 | 1.7 | 3.8 | 1.7 |

| `wall` | draws | triangles | textures MiB | CPU ms | GPU ms, mean (min to max) | scene | sun map | AO | bloom + composite |
|---|---|---|---|---|---|---|---|---|---|
| before (9fc8bc68) | 199 | 239,778 | 5.8 | 5.6 | 16.4 (16.1 to 16.9) | 9.4 | 1.8 | 3.4 | 1.8 |
| + surface maps (#365) | 199 | 239,778 | 8.4 | 6.1 | 17.8 (17.5 to 18.1) | 10.6 | 1.8 | 3.4 | 1.9 |
| + levels of detail (#376) | 250 | 185,210 | 8.4 | 6.5 | 17.0 (16.7 to 17.3) | 10.2 | 1.6 | 3.4 | 1.9 |
| + trim sheet (#369) | 250 | 185,210 | 8.9 | 6.6 | 16.8 (16.6 to 17.1) | 9.8 | 1.6 | 3.4 | 1.9 |
| + kit and runs (#370) | 251 | 185,476 | 8.9 | 6.5 | 17.2 (16.9 to 17.7) | 10.1 | 1.6 | 3.5 | 1.9 |
| + the doorway (#377) | 222 | 163,352 | 8.9 | 6.2 | 16.7 (16.4 to 16.9) | 9.5 | 1.6 | 3.7 | 1.9 |
| **now** | 222 | 163,352 | 8.9 | 6.2 | 16.6 (16.3 to 17.5) | 9.6 | 1.5 | 3.5 | 1.9 |
| now, without the maps | 222 | 163,352 | 8.9 | 5.7 | 15.4 (15.1 to 15.5) | 8.5 | 1.5 | 3.4 | 1.8 |
| now, without the levels | 203 | 203,350 | 8.9 | 6.2 | 17.0 (16.8 to 17.2) | 9.8 | 1.7 | 3.5 | 1.9 |

| `threshold` | draws | triangles | textures MiB | CPU ms | GPU ms, mean (min to max) | scene | sun map | AO | bloom + composite |
|---|---|---|---|---|---|---|---|---|---|
| before (9fc8bc68) | 121 | 118,289 | 5.8 | 5.0 | 19.0 (18.5 to 19.8) | 12.4 | 1.3 | 3.5 | 1.8 |
| + surface maps (#365) | 121 | 118,289 | 8.4 | 5.4 | 20.0 (19.7 to 20.5) | 13.3 | 1.3 | 3.5 | 1.8 |
| + levels of detail (#376) | 144 | 104,249 | 8.4 | 5.7 | 19.7 (19.5 to 20.1) | 13.2 | 1.1 | 3.5 | 1.8 |
| + trim sheet (#369) | 144 | 104,249 | 8.9 | 5.6 | 19.6 (19.2 to 20.2) | 13.0 | 1.2 | 3.5 | 1.8 |
| + kit and runs (#370) | 148 | 104,471 | 8.9 | 5.9 | 19.3 (19.1 to 19.5) | 12.8 | 1.2 | 3.5 | 1.8 |
| + the doorway (#377) | 152 | 108,237 | 8.9 | 5.8 | 20.1 (19.5 to 21.3) | 13.4 | 1.2 | 3.7 | 1.8 |
| **now** | 152 | 108,237 | 8.9 | 5.9 | 19.5 (19.2 to 20.0) | 13.1 | 1.1 | 3.5 | 1.8 |
| now, without the maps | 152 | 108,237 | 8.9 | 5.4 | 18.9 (18.5 to 19.4) | 12.4 | 1.2 | 3.5 | 1.8 |
| now, without the levels | 131 | 123,143 | 8.9 | 5.6 | 20.0 (19.5 to 20.4) | 13.4 | 1.2 | 3.5 | 1.8 |

| `inside` | draws | triangles | textures MiB | CPU ms | GPU ms, mean (min to max) | scene | sun map | AO | bloom + composite |
|---|---|---|---|---|---|---|---|---|---|
| before (9fc8bc68) | 330 | 384,734 | 5.8 | 6.8 | 16.0 (15.6 to 16.7) | 9.0 | 1.8 | 3.6 | 1.5 |
| + surface maps (#365) | 330 | 384,734 | 8.4 | 7.2 | 17.5 (16.9 to 18.2) | 10.4 | 1.9 | 3.6 | 1.6 |
| + levels of detail (#376) | 383 | 275,334 | 8.4 | 7.6 | 16.7 (16.3 to 16.9) | 9.9 | 1.5 | 3.6 | 1.6 |
| + trim sheet (#369) | 383 | 275,274 | 8.9 | 7.8 | 16.8 (16.1 to 18.0) | 9.9 | 1.6 | 3.6 | 1.6 |
| + kit and runs (#370) | 385 | 274,316 | 8.9 | 7.3 | 17.3 (16.1 to 20.8) | 10.1 | 1.6 | 3.8 | 1.6 |
| + the doorway (#377) | 389 | 278,142 | 8.9 | 7.9 | 16.8 (16.6 to 17.3) | 9.9 | 1.6 | 3.6 | 1.6 |
| **now** | 389 | 278,174 | 8.9 | 7.9 | 16.8 (16.6 to 17.1) | 10.0 | 1.6 | 3.6 | 1.6 |
| now, without the maps | 389 | 278,174 | 8.9 | 7.5 | 15.4 (15.3 to 15.5) | 8.6 | 1.6 | 3.6 | 1.6 |
| now, without the levels | 364 | 350,172 | 8.9 | 7.3 | 17.7 (17.0 to 19.6) | 10.6 | 1.8 | 3.7 | 1.6 |

What the table says:

- At wave A the GPU's 16.6 ms is **missed** by 2.9 ms at `street` and at `threshold` (19.5 ms) and by
  0.2 ms at `inside` (16.8 ms); `wall` is at the budget (16.6 ms). Since then only `street` is over
  ([below](#the-street-at-the-end-of-wave-a)). The CPU's 6 to 8 ms fit
  beside it.
- What is left is the scene pass, 12.4 to 13.1 ms at `street` and `threshold`. `threshold` has
  few triangles and misses as much: it is pixels.
- That pass shades a pixel 1.5 to 3.0 times: the mean of the `overdraw` view over the frame is
  1.7 at `street`, 1.6 at `wall`, 3.0 at `threshold` and 1.5 at `inside` (by state alone, without
  the near-first order of ADR 0090: 3.1, 2.9, 2.9 and 2.2). At `threshold` that order takes
  nothing off: a depth prepass or a finer order would pay there (backlog).
- The surface maps cost 0.5 to 1.4 ms of GPU (the scene pass) and 2.6 MiB of textures.
- The levels of detail take 110,000 triangles and 2 ms of GPU off `street`, and add 75 draws: each
  part now draws with its own level, which splits the instanced groups. Merging (#378) would not
  answer them on the PC and the Web: these parts already draw as instanced calls
  ([ADR 0134](adr/0134-static-merging-and-proxies.md), Measured).
- The trim sheet, the kit and the doorway cost nothing that can be told from the noise.
- Roofs have no levels: their triangles are the tiles' edges against the sky, which is what a roof
  shows from the street.

### Draw order, and the street on 2027-01-02 (#381)

The far ring, the sky and the ground each hold the camera inside their bounds, so they were
drawn among the nearest and painted over (ADR 0090 §6). `order: 1` on their materials draws them
after what covers them. GPU ms at High 1920x1080 on the Radeon integrated GPU (alone on the machine,
variants alternated, medians of 12 rounds), on the street as it stood at 1074fc2a (weathering
marks, planting, AO Low, a 1024 sun map in three cascades; 286 / 205 / 145 / 361 draws):

| GPU ms | `street` | `wall` | `threshold` | `inside` |
|---|---|---|---|---|
| without the order | 20.6 | 19.3 | 23.3 | 16.3 |
| with it | 20.7 | 19.1 | 17.9 | 16.3 |
| with it and no parallax on house A's stone | 20.2 | 16.7 | 16.5 | 16.5 |

- The order takes 5.4 ms off `threshold` and changes 5, 6, 3 and 0 pixels of the four pictures
  (two surfaces at one depth).
- The third line is a separate run, paired against "with it": -0.9, -2.8, -1.6 and +0.1 ms. The
  parallax now costs more than the next section says. That table's engine linked the march into
  every surface shader, so it did not show what the march's shader costs the pixels that use it.

### Parallax on house A's stone (#366)

House A's rubble stone is 5 cm deep (24 steps, faded out from 10 to 16 m), with its own shadow;
the height map is the Poly Haven displacement map with its levels stretched, BC4. At `wall`,
where that stone fills the frame, the mortar reads as sunk and the stones cast their edges, at
arm's length. Since wave A it marches 16 steps, faded out from 5 to 9 m, without its own shadow
([below](#the-street-at-the-end-of-wave-a)). It was measured with parallax on the cobbles too (High, 1920x1080, alone on the machine,
5 rounds, variants alternated), on the engine after the parallax, foliage and paint work was
merged:

| Camera | draws | GPU ms before | GPU ms, stone and cobbles | scene pass before | scene pass |
|---|---|---|---|---|---|
| `street` | 323 to 333 | 21.7 (21.2 to 22.4) | 22.0 (21.9 to 22.4) | 14.6 | 15.0 |
| `wall` | 222 to 224 | 18.8 (18.2 to 20.5) | 20.0 (19.8 to 20.1) | 11.8 | 13.1 |
| `threshold` | 152 to 157 | 21.9 (21.5 to 22.4) | 22.7 (22.4 to 23.2) | 15.4 | 16.1 |
| `inside` | 389 | 19.0 (18.7 to 19.3) | 18.7 (18.6 to 18.8) | 12.2 | 12.0 |

Two choices were then measured against each other, in one session:

| GPU ms (scene pass) | `street` | `wall` | `threshold` | `inside` |
|---|---|---|---|---|
| stone and cobbles | 22.07 (15.10) | 19.97 (13.04) | 22.53 (16.07) | 19.11 (12.27) |
| house A's stone alone | 21.52 (14.52) | 19.78 (12.81) | 22.81 (16.22) | 19.05 (12.29) |
| the stone of every house | 22.35 (15.37) | 19.90 (12.87) | 22.88 (16.29) | 22.01 (14.30, one round at 33.47) |

- **The cobbles have no parallax.** It cost 0.55 ms at `street`, and three shots from eyes 20 cm
  apart look the same with and without it: pixels move, no relief is seen.
- **Only house A's stone has it.** On every house's stone it draws 10 less (the stone instances
  again) and costs 0.8 ms more of scene pass at `street`.

The "before" of the first table is the street of "now" above, and it measures 2.1 to 2.4 ms more
at every camera than it did then: the parallax's code was linked into
every surface's shader for a while, and is now in the shaders of surfaces that have one
([ADR 0122](adr/0122-parallax-occlusion.md)).

## Decals, broken edges and the light: what each one earns

Measured alone on the machine, High at 1920x1080 on the same integrated Radeon,
each content baked apart and the variants alternated in each of 5 rounds; each cell is the median
of the rounds' medians. "Old light" is the street with AO at its default quality, a 2048 sun map
and no cascades. Each row after it changes one thing. The corners were at two divisions in this
run.

| GPU ms | `street` | `wall` | `threshold` | `inside` |
|---|---|---|---|---|
| old light | 21.3 | 20.0 | 23.1 | 17.4 |
| old light + 3 cascades | 21.6 | 20.5 | 25.3 | 17.2 |
| old light + AO Low | 20.9 | 19.2 | 22.3 | 16.5 |
| old light + 1024 map | 20.8 | 19.5 | 22.7 | 17.1 |
| **all three** | 20.5 | 19.3 | 23.2 | 16.1 |
| all three, without the marks | 20.5 | 19.3 | 23.3 | 16.2 |
| all three, without marks and `static` | 20.4 | 19.3 | 23.2 | 16.3 |
| all three, without broken edges | 19.8 | 18.2 | 21.1 | 15.4 |

| CPU ms (draw recording) | `street` | `wall` | `threshold` | `inside` |
|---|---|---|---|---|
| all three | 10.7 | 7.9 | 7.5 | 9.3 |
| all three, without the marks | 8.3 | 6.4 | 6.0 | 8.3 |

- **AO Low** takes 0.4 to 0.9 ms off every view. The pictures are the same at the size they are
  looked at.
- **The 1024 map** takes 0.3 to 0.5 ms; with cascades the near shadows are sharper than with 2048
  and none.
- **Three cascades** cost up to 2.2 ms (`threshold`). They stay for the line of sun under house A's
  shut door, which one map leaks at 60 m ([ADR 0133](adr/0133-house-interiors.md)).
- **`static` on the pieces earns nothing here**: the draws are the same with and without it (no
  merged mesh is made of these pieces). It stays for the engine's merge to use later.
- **The marks** (damp, leaks, moss on the walls) cost no GPU time and 1.0 to 2.4 ms of CPU: their
  3,032 triangles take the CPU path (`why=texture_alpha`). A GPU path for decals would give it back.
- **Broken edges** on house A's two front corners cost 0.7 to 2.1 ms at two divisions. In a second
  session (7 rounds) one division took back 0.5, 0.6, 1.3 and 0.4 ms of that, and at 2 m the two
  cannot be told apart, so they are at one.

### Broken edges on the corners (#368)

`models/street_corner_stone_worn` is the corner stone with `relief_edges` (5 cm wide, one
division, the dressed sheet's height, 40 mm; PC and Web). Only house A's two front corners use it,
the ones a walker passes. At two metres the stones read as worn blocks; from the `street` camera
one barely sees it.

Not for the kit. The corner stone is 36 small blocks, so the strip multiplies it:

| Triangles | corner stone | the street view |
|---|---|---|
| plain | 440 | 291,000 |
| one division, house A's front corners | about 11,000 | 312,000 |
| two divisions, house A's front corners | 38,144 | 366,000 |
| two divisions, every corner, foundation and wall part | | 2,660,000 |
| three divisions, per corner stone | 88,348 | |

At three divisions the foundation corner passes the 16-bit index limit (72,405 vertices), and the
garden wall's stone range would take the dressed sheet's height.

### A surface palette and painted masks, measured and left out (#367, #372)

The street wears neither. Both were tried on 2027-01-02 and taken out. A palette
(`_ENTRY` per face, one draw a part, the plaster's color as `palette_tint`) trades draw
calls for time in every pixel it covers, and the street's frame is the GPU's.

Measured on the same Radeon at 1920x1080 High, one binary over both contents, alternated in
both orders (4 or 6 rounds, the median of the paired differences; GPU clock 1.0 to 1.3 GHz):

| On the palette | `street` | `wall` | `threshold` | `inside` | Draws at the four |
|---|---|---|---|---|---|
| nothing (GPU ms) | 19.2 | 16.52 | 16.09 | 15.56 | 296 / 210 / 146 / 367 |
| upper walls, gables, beams | +0.62 | +0.39 | +0.47 | -0.18 | 260 / 172 / 128 / 319 |
| gables and beams only | +0.19 | +0.28 | +0.02 | -0.05 | 281 / 195 / 141 / 348 |
| every stone wall and the foundations | +0.02 | -0.19 | +0.34 | +1.33 | 278 / 193 / 144 / 332 |
| stone walls without openings | +0.14 | +0.01 | +0.12 | +0.76 | 292 / 206 / 144 / 358 |
| foundations | +0.12 | -0.02 | +0.18 | -0.01 | 294 / 208 / 146 / 362 |
| stone walls with a door or a window | +0.14 | +0.03 | +0.01 | +0.62 | 284 / 199 / 146 / 346 |

- The limit is 16.6 ms at `wall`, `threshold` and `inside`, and 0.2 ms more at `street`.
  The upper walls break it at `street` (+0.62) and at `wall` (16.95), which has 0.1 ms to
  give.
- The CPU gains at most 0.5 ms (the upper walls at `wall`), and it is not what limits a
  frame here. Equal parts already draw as instanced calls.
- **The door and window walls are inside the limit and still left out.** They buy 12 draws
  at `street` (284 of 300) and cost:
  - 0.6 ms at `inside`, whose picture does not change by a byte (why was not looked into);
  - 10 MiB of textures, 14.6 to 24.6 MiB: the other parts still wear the originals;
  - 10.5 MB of layers (the PC's bake) in the boot group of every game on the engine's
    assets, because a palette has no `groups`;
  - house A's two parts as second models, since its stone is marched;
  - the stone's occlusion baked into a second color picture: a palette has no occlusion
    map, and without it the walls drew flat.
- **Painted masks** (`auto_masks`) stay on the GPU only on a palette part (else 13 ms of
  CPU, ADR 0128), and each painted copy is a draw. Occlusion on the upper walls took
  `street` to 322 draws, over the 300. Ground damp and occlusion on the door and window
  walls took it from 284 to 291 and changed about 5 pixels of the picture. The foundations,
  58 of them, were not painted.

### The house on the hill has a proxy (#361)

`house-g` has `proxy: Auto` on the PC and the Web; the consoles' exports are the same bytes
as before. The bake takes the proxy from 232 m (27 triangles for 64, one draw
for 4), past anything the six cameras or the walk reach, so no number above moves.
A nearer `At(60)` would save 3 draws, but none of the six cameras sees that house, and from
65 m the proxy is a flat box: a proxy's colors are per vertex, and the timbers and windows
are the texture's. An authored proxy model (`proxy: Model`) is what would be needed to
bring it closer.

### Draws

286 at `street` of the 300 asked (`inside` 361: the room and the street through its door) before the
lawn, 294 and 366 with it, 296 and 367 since the marks march house A's stone (#373). What a
model costs at `street`, by leaving it out of the frame:

| Draws | What |
|---|---|
| 88 | wall parts (3 to 5 material ranges each; `wall_stone_window` alone 22, `wall_window` 16) |
| 57 | roofs: planes, edges, verges, ridges |
| 23 | planting |
| 20 | foundations and stairs |
| 18 | retaining wall |
| 80 | the rest: gables 12, corners 10, beams, doors and chimneys 9 each, and the small things |

If the budget is needed again, merge first: (1) the walls' material ranges into one sheet per wall
(`wall_stone_window` has five), then (2) the roofs' verges and edges, which are thin strips drawn
apart.

The marks and the fallen leaves are both decals, sorted by distance among each other: textured,
they alternated and `street` took 400 draws. The marks have `order: 1`: every leaf first, then
every mark.

## The street at the end of wave A

Taken again at wave 5: High at 1920x1080 on the same integrated Radeon, medians of 8 rounds with the
renderer before and after alternated in one process, clock 1.8 to 1.9 GHz (16.6 ms is the budget;
the street draws 294 / 209 / 145 / 366 calls at `street`, `wall`, `threshold` and `inside`). "Before" is the same
content with the march's pipeline on every draw of house A's stone:

| | `street` | `wall` | `threshold` | `inside` |
|---|---|---|---|---|
| GPU ms before | 19.3 | 18.1 | 17.4 | 15.7 |
| **GPU ms** | **18.9** | **16.5** | **16.3** | **15.8** |
| over 16.6 ms | 2.3 | none | none | none |
| CPU ms (draw recording) | 7.6 | 6.1 | 5.6 | 7.6 |
| Overdraw, fragments a pixel | 1.66 | 1.54 | 1.97 | 1.50 |

- **What took `wall` and `threshold` under the budget** is the module the march is compiled in
  (ADR 0122 §12): house A's stone has no layers and no shadow of its own, and without their code
  the shader runs 4 waves a SIMD instead of 3. 1.6 ms at `wall`, 1.1 at `threshold`. A draw past
  the fade takes the flat pipeline (§11): 0.3 ms at `street`.
- **`wall` is inside by 0.1 ms**, and its slowest round was 16.75: there is no room there.
- **The marks that march the stone under them** (ADR 0129 §8) came after the table: 0.1 ms or less.
  Four rounds of the tree before and after, alternated, give 19.1 and 19.2 ms at `street`, 16.5 and
  16.55 at `wall`, 16.0 and 16.1 at `threshold`, 15.5 and 15.6 at `inside`.
- **`street` is over by 2.3 ms**, and the march is not the reason: it is the view with the most
  geometry (339,000 triangles), the planting and the sun's cascades.

The march itself, measured at the end of wave A (before the change above, each against the others in
one session):

| GPU ms | `street` | `wall` | `threshold` | `inside` |
|---|---|---|---|---|
| 24 steps, 10 to 16 m, own shadow (before) | 20.0 | 18.4 | 17.7 | 15.8 |
| **16 steps, 5 to 9 m, no shadow (committed)** | 19.9 | 18.3 | 17.4 | 15.6 |
| 24 steps, 5 to 9 m, no shadow | 20.2 | 18.4 | 17.5 | 15.7 |
| no parallax | 19.5 | 16.2 | 15.8 | 15.6 |
| committed march, without the three `order: 1` | 20.0 | 18.7 | 22.3 | 15.5 |

- **A cheaper march is not the lever.** At `wall` the stones fill the frame within 5 m, so the
  march runs on them whatever it fades to: 16 steps and no shadow take back 0.1 to 0.3 ms, within
  the noise. The march is kept: it is the only depth the joints have.
- **`order: 1`** on the ground, the far ring and the sky takes `threshold` from 22.3 to 17.4 ms and
  from 3.03 to 2.00 fragments a pixel.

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
not timed: the scene player did not load this scene's group then (it does now). On a machine busy with other builds
the same change took 11 s in Blender and 45 s in the bake; the bake also compressed the group's bundle then, which it no longer does.

The vertex colors of the ground are its three weights mixed to one color; `soil()` in
`old_street_layout.py` keeps the weights apart (dirt, dry grass, moss), ready for `SurfaceLayers`.

## What hurt, issue by issue

| Issue | What the street ran into |
|---|---|
| #365 surface maps | Every set had a normal, a roughness, an occlusion and a height map, and no material could read them: stone and cobbles were flat in the light. The materials read them since #365. |
| #366 parallax | At `wall`'s grazing angle the joints between stones had no depth. House A's stone marches since #366 ([above](#parallax-on-house-as-stone-366)). |
| #367 palettes | One texture per material range, so the street asks for 12 textures, and a wall with a window for several draws. Dressed stone is the plaster's texture under a tint. The five plaster colors are five materials, and the houses can't share a prefab, because `materials` belongs to the entity and a prefab's override has no such field. Layers are written in a material file since #188. A palette was tried on the walls since and left out: it costs GPU time, which the street does not have ([measured](#a-surface-palette-and-painted-masks-measured-and-left-out-367-372)). |
| #372 painted masks | Left out with the palette: on another model a painted copy is drawn on the CPU, and on either it is a draw of its own ([measured](#a-surface-palette-and-painted-masks-measured-and-left-out-367-372)). |
| #368 relief | The stones that stand out of the wall and the tiles' edges are geometry placed by hand: a stone wall with one window is 2,746 triangles. Each such stone needs a patch of the texture that holds one stone, found by eye. |
| #369 trims | Dressed corners, arches and sills had no strip to wear. They wear a trim sheet since #369. |
| #370 kits | The prefabs were written by a script: 1,000 entities nobody would place by hand, with the curve, the lean and the hairline overlaps in `along()` and `pose_on_slope()`, and no check that two parts met. The walls, kerbs and houses are kit parts and runs since #370. |
| #371 building helpers | Worn edges, crooked beams and dirt in the corners are our own code in `old_street_mesh.py`. |
| #373 decals | No leak, crack or stain at first. Projected decals mark the walls, the door and the ground since #373. |
| #374 foliage | At first 210 tufts of grass, 5 ivies and 126 trees and bushes were entities of their own, placed by the script, and nothing moved. Cards needed normals of a ball each to not turn black in the shade. The tufts are one lawn by rules since #374 (`assets/foliage/street.foliage.ron` over `models/street_lawn`, 7 a square metre), in a light wind; the PC and the Web draw it. It costs the GPU no more than the tufts did: at 1080p High, -0.3 to +0.0 ms at the six cameras (`street` 19.9 to 19.6, `wall` 18.4 to 18.1, `threshold` 17.3 to 17.1, medians of three rounds alternated), and 27,000 more triangles and 8 more draw calls at `street` (294 of 300; 5 more on WebGL2). The debug build's CPU records 0.6 to 0.7 ms more at `wall` and `threshold`; the release web build does not show it. The ivy and the trees stay entities (a wall lawn would need a mesh of its own), and no material sways, so the bushes and trees stand still. The consoles draw no grass. |
| #375 ground | The round trip above. The near ground and the hills are two meshes, and the seam between them still shows a little in `birdseye`. |
| #376, #378 detail and merging | At first no level of detail and nothing merged: 433,001 triangles in the street view from 1,428 pieces. The models have levels since #376. The street's pieces stay `merge: Never`: on the PC and the Web equal parts already draw as instanced calls ([ADR 0134](adr/0134-static-merging-and-proxies.md), Measured). |
| #377 doors | The kit's walls belong to the street, so the room needs its own front and side walls to be there with the door shut. A room's box must reach the outer face of its doorway (`scene check` says by how much). The room's opening must be a hair wider than the street's jambs, or it shows as a second frame from outside. |
| #379 shadows | At first one map of 2048 over 60 m. Three cascades of 1024 over 60 m since #379; what stands farther casts nothing, and a closer limit would take the shadows out of the street view. |
| #363 density | Metres per repeat are a table in the kit (`TILE`). `scene check` reports each model's texel density since #363. The PC's bake encodes the 3DS preview from the 1024 master even where the 3DS has its own 256 one: with `ETC1` on the 3DS a clean bake of the street's assets took 256 s of CPU, with `RGB565`, which the scene uses now, 26 s (`bake_cost`). |
| Scene player | When the street was built it did not load the asset groups a scene requires. It does now. The walk above is a game of its own (`examples/old-street`). |
| #362 look development | `scene shot` has no MSAA and no mip chains, and hides by cell only with `--camera`, so its picture of the street is not the street. The harness exists for that reason. |
| Consoles | See below. |

### The consoles

- **The N64's frame was estimated at 260 ms at the start** (`scene budget --platform n64`, from the
  scene's camera: 47 draws, 3,966 triangles), against 50 ms, and the first walk measured 280 ms in ares:
  39 of the 47 draws were transformed by the CPU, 34 of them because a textured face deeper than 3 units
  is split there, and more RAM changed nothing. With the world drawn at 1/4 and a lighter street the walk
  measures 53.2 ms mean, 67.0 p95 ([above](#the-walk-timed-on-each-target-2027-01-02)).
- **The 3DS transforms all 47 draws on the CPU** (`textured mesh`): its GPU path takes no textured
  models. Over the walk the CPU takes 17.8 ms mean, 22.8 p95, in Azahar (above).
- **No console or browser loads the scene file**: they play it compiled in, through the walk (above),
  which times them too. The console pictures here are the PC's simulation. `scene budget --platform web`
  counts 166 calls.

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

