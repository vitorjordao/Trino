# ADR 0135: The sun's shadow map in cascades

Status: accepted (January 2027, GitHub #379, epic #381)

## Context

The map tier (ADR 0025) fits one depth map over the view out to `ShadowSettings::distance`.
On a street of 150 m or more, the texel is tens of centimetres everywhere: a 10 cm beam
next to the camera breaks into dashes, or the distance is cut and the far buildings cast
nothing. Splitting the view by depth gives each part its own map.

Consoles keep blobs and planar shadows: this is the PC and the Web only.

## Decisions

### 1. Settings: the game asks, the preset caps

- `ShadowSettings::cascades` (1 to 4; 0 takes the preset's; default 1) and
  `cascade_split` (0 = even lengths, 1 = logarithmic; default 0.75).
- `QualitySettings::shadow_cascades`: Low 1, Medium 2, High 3, Ultra 4; consoles 1.
- `ShadowSettings::cascade_count(preset)` is the count drawn.
- The default of 1 means no existing game changes. A game opts in with 2 to 4, or with 0
  to follow the player's preset.
- Scenes: `environment.shadows.cascades` and `cascade_split` (scene v18). A baked scene
  carries them (TSCN v28, a `CASC` chunk, written only for a scene that asks for more than
  one map, so every other blob keeps its bytes): `BakedScene::shadows` returns them on the
  PC and the Web, and the consoles, which draw no shadow map, leave the chunk alone. The
  exported code (`scene export`) names them too. Prefabs have no shadow settings, so the
  prefab version does not change.

### 2. One cascade is the old path

A frame of one cascade runs the code it ran before: the same pipelines, passes, zones,
uniforms and goldens (`cascades_off.rs` holds the pipeline counts and the two frames the
base engine drew). Everything below is built by the first frame that splits the map, or
ahead by a warm-up: one that asks (`PrecompileRequest::with_cascades`, the runner's
`RunConfig::warm_cascades`), or any warm-up once a frame's shadows asked for cascades, at
this preset or another (`cascades: 0` on Low, raised to High by the player). The linear
tier's cascade variants are many, and a warm-up takes them in only once such a frame had
linear light: without that split the browsers' self-test compiled 16 and 12 more pipelines
in one warm-up and its WebGPU run passed its time limit.

### 3. The splits and the fits (`trino_core::shadow_cascades`)

- `Splits` mixes the logarithmic and the even split by `cascade_split`. Neighbors overlap
  in a blend band: the last 15 % of each cascade's length.
- A pixel takes its cascade by **view depth**, not by which box holds it. Each cascade's
  box holds the sphere around its slice of the view, so a pixel always has its map and the
  switch is a plane in view space.
- Each box is the sphere's fit of ADR 0025 (`box_fit`): it moves in whole texels, so a
  sliding camera does not crawl.
- `CascadeLookup` is the CPU reference: the same choice, blend and filter.

### 4. One atlas

One `Depth32Float` texture holds the maps as tiles: 2 side by side, 3 or 4 in a 2 x 2.
No new bind group, no new binding in the linear tier, and no texture array (WebGL2's
cube trap, ADR 0084 §2). A tile is the map size, at most the quality preset's (2048;
1024 on Low) and clamped so the atlas fits the device: a game's own 4096 would take an
8192² atlas, 256 MB. The atlas goes when a frame's shadows are off or on a tier without
a map.

### 5. The maps are kept

- With two cascades or more, every box is 20 % wider than its slice needs (`KEEP_MARGIN`),
  and the map is kept while it stays valid. With one cascade there is no margin (the old
  path).
- It is **lost**, and drawn at once, when the box no longer holds the slice, the sun turned
  about 3 degrees, or the settings changed. Every map is lost when the frame before planned
  no cascades, when more than half of the casters are gone with no successor (one of the
  same model within two radii of where it was), or when more than half of those that stood
  still are gone. A caster that moves or animates has a successor, so a crowd does not read
  as another level; the next level built from the same pieces pairs up too, and what stood
  still leaving tells it. (A single still caster that starts to move draws every map once.)
  Only casters unchanged for 30 frames count as standing still: five characters of a 60 Hz
  simulation on a 120 Hz screen change every second frame, and by the one frame before they
  read as another level every other frame (`casters_that_step_every_second_frame_are_not_
  another_level`).
- Without still layers (below), the first two maps are **drawn at once** as well when a
  changed caster casts into their box and lies in or near their slice (within two radii of it, along the view), or its
  shadow, swept along the light, crosses the slice's part of the view: a runner's shadow
  stays under its feet, and so does that of a bird or a companion behind the camera under a
  low sun. Farther maps wait their turn.
- A map is **stale** when the camera used half the margin, the sun turned at all, or a
  caster over its box changed (the casters' state hash, as the lamps' maps do). At most one
  stale map is drawn a frame, the oldest first; none in the frame of a lost far one, and
  beside a far one drawn for a moving caster only every other frame. Standing still with
  nothing moving near, no map is drawn.
- Any turn of the sun is stale: a low sun moves a shadow's tip by `h / sin²(elevation)`
  for each radian, so a tenth of a degree at 15 degrees is 0.3 m for a 10 m house. While
  the sun moves, one map a frame is drawn, in turn, and each lags by up to two frames with
  three maps (three with four).
- `PcFrameTimes::cascades_drawn` and `cascades_kept` count them; a map that only got its
  movers drawn again counts as drawn. Each map has its own GPU zone (`cascade 0` to
  `cascade 3`).

**Movers over the still casters** (above the Low preset). Redrawing a map because one
character moved draws all of its still casters again, which is where the walking cost went
(3.4 times one map). So a caster that changed in the last 30 frames is a *mover*, and a map
movers cast into keeps the depth of the still ones in a texture of its own. A frame in which
only movers changed copies into the atlas the rectangles they touched now and in the frame
before (the caster's sphere over the map, 1.25 times as wide and 4 texels more), and draws
the movers over them: in every map, every frame, so their shadows do not lag (but in a farther map whose still casters changed and which waits its turn to be drawn whole, a frame or two). The still ones
are drawn again only for a new box, and in the first two maps at once when one of them
changes. A mover that reaches past the near side of a kept box, which was fitted to what
cast into it then (a bird flying in, a lift), would be clipped off its own map: the map gets
a new box at once (`a_mover_that_enters_high_up_casts`). A copy is not free either: it
writes depth from the fragment shader, and with 300 swaying bushes it cost more than drawing
their few still neighbors again. So a map with more than 32 movers that are no fewer than
its still casters keeps no layer and is drawn as without one (`many_movers_are_drawn_whole`);
it needs a quarter fewer to keep one again. A first rule also flooded a map whose movers'
rectangles were half the tile: on a street 33 walkers, or one 4 m mover, brought back whole
redraws every frame (the fifth review). Big movers keep the layer
(`big_movers_keep_the_layer_and_copy_the_tile_once`): rectangles that add up to the tile
(this frame's and the last's) are copied as the whole tile once. The copy is a draw that writes `frag_depth`: WebGPU copies depth only by whole
subresources, and WebGL2 not at all. A caster that stops is drawn with the still ones after
30 frames. A caster that sways is always a mover. A layer is made when a mover first casts
into its map and stays until the atlas goes; it is one more map of memory, counted in
`video_memory`. Low keeps one map, and a custom preset with Low shadows keeps no layers.
`movers_over_the_still_casters_show_what_fresh_maps_show` holds the picture to maps drawn
anew while casters walk, stop, walk again and stop casting.

A plant of a casting species is drawn past `near` at a size that changes with the eye's
distance, so a walking camera would make every one of them a mover. Under cascades its size
moves in steps of 1/16, rounded up (`Renderer::plant_size_step`, 0 otherwise;
`a_stepped_size_holds_while_the_eye_walks`). A plant that sways in the wind is a mover
whatever its size.

A moving caster therefore updates at once the shadow that falls in the first two slices; a
shadow it throws far past them may follow a frame or two later. The third review found the
movers behind the camera: by their own depth alone their shadows moved at a third of the
frame rate (`a_mover_behind_the_camera_casts_where_it_is`). The first rule was added in
review: the first version let a runner 6 to 10 m away trail 10 to 20 cm
(`a_runner_keeps_its_shadow_at_its_feet`: 4310 pixels past 8/255 without the rule, 0 with
it). The first map was redrawn whenever its box moved until the second review: any step
moved it, so walking drew it every frame.

**The last cascade is coarser than one map.** Its slice is the sphere around the whole
view, and the margin adds 20 %: at 60 m with 2048² maps a texel is 8.3 cm against one map's
6.9 cm, from about 15 m outward; at 150 m, 20.7 against 17.3 cm. A smaller margin for it
alone would draw it more often as the camera turns, so it is kept. The first map's texel
is 20 % larger for the same margin, still far below one map's.

### 6. Casters

- Each caster goes into the maps whose box it may shade: its bounding sphere against the
  box along the light. The triangles are transformed once and shared.
- With a normal bias the pull is in texels of each map, so the triangles are per map.
- The key that drops every map holds the tile size, the count, the splits, the aspect of
  the picture before any render scale, and the normal bias. The field of view is not in
  it: a wider one loses the maps that no longer hold their slice, a much narrower one
  marks them stale (an animated field of view and dynamic resolution keep the maps).
- A caster's state holds its geometry, pose, matrix,
  cutout settings, the revision of each cutout texture and how textures are sampled; a
  cutout read from a render target counts as changed every frame.
- The wind (ADR 0130) and a parallax's sunk casters (ADR 0122, composited frames) are in
  that state too, and the cascades' triangles take both, as one map's do. A swaying caster
  is a changed caster every frame: plants that cast near the camera make maps 0 and 1 draw
  every frame, standing or walking.
- A caster no drawn map needs is still counted as still (`SunCasters::see`, under each
  map's pull with a normal bias), so the kept triangles survive.
- The buried faces of #370's foundations cast like any other. #370 checks that no
  foundation floats but marks no face in the bake, and no other data says which faces are
  under the ground (a receiver plane is not the ground). Once a bake marks them,
  `world_triangles` is where they are left out.

### 7. Reading them

- **Base tier**: a second composite (`shadow_map.wgsl` with its params grown, plus
  `shadow_cascades.wgsl`), with contact hardening, the height fade, and the distance, fog
  and edge fades of the one-map composite. The edge fade applies to the last cascade only.
- **Linear tier**: a variant of the linear shaders (`linear::Maps { cascades }`, also for
  the toon, linear-blend and surface-map twins, ADR 0121) whose `sun_visible` reads the
  atlas. The linear tier has no contact hardening, as with one map. A frame with no caster
  has no cascades: a warm-up that did not ask for linear light compiles the linear cascade
  family at the first frame that casts into it (3 pipelines in `lazy_pipelines` run with
  cascades on), as it does any linear family it was not asked for.
- Translucent receivers, lamps' maps, render targets and MSAA behave as with one map.
- The debug view paints each cascade: red, green, blue, yellow.

### 8. Editor

Scene settings › Shadows has Cascades and Split, and shows the texel size in cm at the
near and far end from the scene camera. The Scene view's shadow debug view paints the
cascades.

## Measured

AMD Radeon Graphics (RADV RENOIR), Vulkan, 1920 x 1080, release build with the trace zones,
`trun --bench` (January 2027). The GPU clock was 1.3 GHz or more in every run kept.

**The old street of #361** (`env/street`'s scene and assets, High, its `distance` of 60 m
and 2048 maps, linear light, 4x MSAA), camera `street`. Two bench calls, runs of 200 frames
that alternate the builds. The second call repeated the first alone on the machine; the GPU
clock fell in two of its three runs, so only one of them counts. GPU frame in ms:

| first call, means of 3 runs | standing | walking | walking with a character | walkers |
|---|---|---|---|---|
| no shadows | 22.26 | 22.63 | 22.54 | 22.32 |
| one map | 24.56 | 25.03 | 24.80 | 24.46 |
| 3 maps | 24.94 | 25.37 | 30.16 | 29.12 |
| maps drawn a frame | 0 | 0.06 | 2.5 | 2.5 |

| second call, 1 run | standing | walking | walking with a character | walkers |
|---|---|---|---|---|
| no shadows | 22.85 | 23.43 | 22.83 | no run |
| one map | 25.17 | 25.31 | 25.04 | no run |
| 3 maps | 25.04 | 25.62 | 30.48 | no run |

The sun's shadow (the frame with it minus the frame with no shadows in the same run), 3
maps over one map:

| | standing | walking | walking with a character | walkers |
|---|---|---|---|---|
| second call | 0.95 | 1.17 | 3.46 | no run |
| mean of the runs of both calls | 1.12 | 1.15 | 3.40 | 3.22 |
| min to max | 0.95 to 1.28 | 1.01 to 1.22 | 3.19 to 3.52 | 2.79 to 3.45 |

Walking moves the camera 6 cm a frame, ahead and back over 6 m; the character is a
person-sized caster 3.5 m ahead of that camera; the walkers are twelve of them, 4 to 48 m
ahead of a camera that stands.

**#379 asks for about 1 time one map standing and at most 1.5 times walking.** A camera that
walks alone meets it (1.15). **With a caster that moves near the camera (a third-person
character, a crowd) it is not met** (3.2 to 3.4): maps 0 and 1 hold it and are drawn every
frame, the third every other frame, against one map drawn once.

Per pass, walking with a character: one map's `sun map` 1.81; cascade 0 1.82, cascade 1
2.98, cascade 2 1.58 (every other frame). Walking alone: cascade 0 1.91 on 1 frame in 20,
cascade 1 3.11 on 1 in 100. The scene pass, which reads the maps, takes 17.71 against 15.68
walking and 17.53 against 15.37 standing: with no map drawn, 3 maps cost 2.2 ms more to
read and save the 1.82 ms one map takes to draw.

Keeping map 0 too (with the margin and the far maps' rules) took walking from 1.65
(1.64 to 1.66, 2 runs of the first call) to 1.15.

The 1080p walk of `a_walk_at_1080p_shows_what_fresh_maps_show` draws 0.05 maps a frame.

**Repeated on the branch's final tree** (after the third review and the merge of parallax
and foliage), 3 runs of 150 frames, with a fifth case, a sun that turns as a ten minute day
does (0.01 degrees a frame), the camera standing:

| 3 maps over one map, sun's shadow | standing | walking | walking with a character | walkers | moving sun |
|---|---|---|---|---|---|
| mean | 1.15 | 1.18 | 3.69 | 3.14 | 1.94 |
| min to max | 1.13 to 1.17 | 1.15 to 1.22 | 3.57 to 3.76 | 3.02 to 3.34 | 1.84 to 2.13 |

Under the moving sun one map is drawn a frame, the three in turn (1.14, 3.01 and 1.87 ms a
pass): the sun's shadow is 4.40 ms against one map's 2.27.

**With the still layers** (3 runs of 120 frames in one session; a run whose GPU clock fell
under 1300 MHz is left out, which leaves two for the first three cases and the moving sun):

| 3 maps over one map, sun's shadow | standing | walking | walking with a character | walkers | moving sun |
|---|---|---|---|---|---|
| runs | 0.90, 1.13 | 1.03, 1.52 | 0.75, 1.07 | 1.07 to 1.10 (3) | 1.88, 1.97 |

The denominator is about 2.5 ms of a 25 ms frame, so 0.2 ms of noise is 0.1 of a ratio.
Walking with a character went from 3.69 to about 1 and walkers from 3.14 to 1.1: #379's 1.5
is met there.

**A crowd and a truck** (the fifth review; one session of 100-frame runs, its first flood
rule patched back for "before"): 40 walkers, and one mover of 5 m, 8 m ahead.

| 3 maps over one map, sun's shadow | 40 walkers | one 5 m mover |
|---|---|---|
| with the area test (before) | 2.85 to 3.10 | 1.53 to 1.71 |
| movers no fewer than the still casters (now) | 1.54, 1.65 | 1.64 to 1.99 |

The walkers' maps went from 4.65 ms a frame to 1.65 (one map: 1.81). The truck's cascade 0
is 0.32 ms dearer now (1.56 against 1.24): copying most of a tile costs more than drawing
its few still casters whole. In both, most of what is left above 1 is the scene pass reading
three cascades, 1.4 to 1.9 ms more than reading one map.

**What stays above 1.5**, known limits:

- **A big mover or a big crowd: 1.5 to 2.0** (the table above).

- **A moving sun: 1.9** (1.88, 1.97). Every map is stale at every frame, one is drawn a
  frame and the still layers cannot help.
- **Swaying casters: 2.0 to 2.4.** 20 still houses and swaying bushes, GPU frame in ms:
  40 bushes, off 2.24, one map 3.81, three maps 5.41 (2.0 times one map's shadow); 300
  bushes, 3.26, 5.11, 7.51 (2.3). They are all movers and outnumber the still casters, so
  the maps are drawn whole: without layers, 5.21 and 7.46; with a layer for the 300, 10.04.
- **A mover that climbs** (a bird rising over the street) leaves the near side of every map
  it casts into at once, each fitted with the same 1 m of room: at 10 m/s about 10 times a
  second the three or four maps are drawn whole in one frame (by the code, not measured; the
  street's three maps took 1.14, 3.01 and 1.87 ms a pass).

**In a browser** (2027-01-02, Chromium 153, WebGL2 over ANGLE's Vulkan on a Radeon Renoir iGPU, 1920 × 1080, the
GPU time of each frame by a timer query, off and on alternated in one page over four rounds of
40 frames. The GPU clock was not pinned (400 to 1600 MHz sampled).) One cascade against High's three differs by -0.6 ms at the street
camera and +0.7 ms at a wall, against Medium's two by +1.4 and +1.0 with rounds from -0.6 to
+4.2: more cascades have no cost the run can tell from noise.

**N64** (`mips64-elf-size`, against the base of the branch): +256 bytes of text and +40 of
data, from the new settings fields; no cascade code is linked.

## Consequences

- Up to four light passes instead of one when everything is redrawn; usually one or two.
- The atlas takes up to 4 x the one map's memory (2 x 2 tiles of 2048²: 64 MB), and each
  map that movers cast into one more map (2048²: 16 MB; High's three 48 MB, Ultra's four
  64 MB).
- A game that sets the count follows the preset's cap, so Low draws one map.
- Light along creases (an eave against a wall, seen on a trial house built from the
  kits): with one map a receiver within about two texels of its caster reads as lit (the
  offset along the normal and the depth bias are each about one texel of the map, and one
  map over a long view has a large texel). The cascades' smaller near texels remove it in
  the probe `cascades_crease.rs` (60 m, 1280 x 720: eave 649 + 2169 leaked pixels with one
  map, 0 with three; sloped roof 23 + 2530, 0 with three). A normal rebuilt from two
  pixels a side was tried and dropped: it leaked 10 pixels on the sloped roof.
- Open: with one map (Low, or a game that does not ask for cascades) the leak remains, as
  on `main`. Also on `main` and unchanged: the composite leaves the picture's top row and
  left column unshadowed (its normal has no neighbor there).
