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
- Scenes: `environment.shadows.cascades` and `cascade_split` (scene v18). TSCN does not
  carry them: a `BakedScene` on the PC and the Web draws one map, unless the game sets
  `ShadowSettings::cascades` itself. `cargo xtask scene check` says so for a scene that
  `[scenes.*]` bakes (a warning: the bake takes any warning of its own for a refusal), and
  the editor's Play here copies the count from the scene, as it does AO and linear light.
  Prefabs have no shadow settings, so the prefab version does not change.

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
cube trap, ADR 0084 §2). A tile is the map size, clamped so the atlas fits the device.

### 5. The maps are kept

- With two cascades or more, every box is 20 % wider than its slice needs (`KEEP_MARGIN`),
  and the map is kept while it stays valid. With one cascade there is no margin (the old
  path).
- It is **lost**, and drawn at once, when the box no longer holds the slice, the sun turned
  about 3 degrees, or the settings changed. Every map is lost when the frame before planned
  no cascades, or when more than half of the casters are gone with no successor: one of the
  same model within two radii of where it was. A caster that moves or animates has one, so
  a crowd does not read as another level.
- The first two maps are **drawn at once** as well when a changed caster casts into their
  box and lies in or near their slice (within two radii of it, along the view): a runner's
  shadow stays under its feet. Farther maps wait their turn: there a walker moves less than
  a texel a frame.
- A map is **stale** when the camera used half the margin, the sun turned at all, or a
  caster over its box changed (the casters' state hash, as the lamps' maps do). At most one
  stale map is drawn a frame, the oldest first; none in the frame of a lost far one, and
  beside a far one drawn for a moving caster only every other frame. Standing still with
  nothing moving near, no map is drawn.
- Any turn of the sun is stale: a low sun moves a shadow's tip by `h / sin²(elevation)`
  for each radian, so a tenth of a degree at 15 degrees is 0.3 m for a 10 m house. While
  the sun moves, one map a frame is drawn, in turn, and each lags by up to two frames with
  three maps (three with four).
- `PcFrameTimes::cascades_drawn` and `cascades_kept` count them. Each map has its own GPU
  zone (`cascade 0` to `cascade 3`).

A moving caster therefore updates at once the shadow that falls in the first two slices; a
shadow it throws far past them may follow a frame or two later. The first rule was added in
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
- A caster no drawn map needs is still counted as still (`SunCasters::see`, under each
  map's pull with a normal bias), so the kept triangles survive.
- Issue #370 will mark underground faces in the bake. `world_triangles` is where they are
  left out.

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
one `trun --bench` run (January 2027).

**The old street of #361** (`env/street`'s scene and assets, High, its `distance` of 60 m
and 2048 maps, linear light, 4x MSAA), camera `street`. GPU frame in ms. Three builds of 4
passes of 2 rounds each were timed in turns (the committed shader and the two tried below);
the table pools the rounds in which the GPU clock stayed at 1.3 GHz or more (16 of 24
standing, 9 walking; the machine was loaded):

| | standing | walking |
|---|---|---|
| no shadows | 27.87 | 27.27 |
| one map | 30.24 | 30.43 |
| 3 maps | 30.55 | 32.35 |
| the sun's shadow, one map | 2.42 | 2.96 |
| the sun's shadow, 3 maps | 2.69 | 4.93 |
| ratio | 1.11 | 1.66 |

- The two rows of "the sun's shadow" are medians of each round's frame with it minus frame
  without. **#379 asks for at most 1.5 times walking and about 1 time standing: standing is
  met (1.11), walking is not** (1.66 on the GPU frame; 1.49 on the wall time of the frame,
  which also holds the CPU's part). 3 maps add 0.3 ms standing and 1.9 ms walking.
- Standing, no map is drawn (one map draws 1.76 ms of them every frame); walking, about one
  a frame.
- What is left is in the scene pass, which reads the maps: 18.4 ms against 15.9 (standing)
  and 18.6 against 16.4 (walking).
- Tried for that read, and left out for no measured gain: a lookup that picks its map
  first and filters outside any loop (scene pass 18.40 walking against 18.63, inside the
  spread), and the same with a blend band of 10 % instead of 15 % (17.83 against 18.35
  standing, but no gain in the frame and none walking).
- CPU (draws and `end_frame`) moves by 0.4 ms at most.

**A generated street** (`cascades_by_zone`: 220 m, no MSAA, linear light off), mean ms,
walking at 3 m/s:

| | map passes | `shadow apply` | all GPU zones |
|---|---|---|---|
| one map, walking | 0.21 | 1.14 | 3.69 |
| 3 maps, walking | 0.58 | 1.62 | 5.40 |
| 3 maps, standing | 0.01 | 1.67 | 4.38 |

The 1080p walk of `a_walk_at_1080p_shows_what_fresh_maps_show` draws 1.02 maps a frame.

**N64** (`mips64-elf-size`, against the base of the branch): +256 bytes of text and +40 of
data, from the new settings fields; no cascade code is linked.

## Consequences

- Up to four light passes instead of one when everything is redrawn; usually one or two.
- The atlas takes up to 4 x the one map's memory (2 x 2 tiles of 2048²: 64 MB).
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
