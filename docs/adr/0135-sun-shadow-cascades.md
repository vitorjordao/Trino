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
  carry them: a `BakedScene` on the PC draws one map. Prefabs have no shadow settings, so
  the prefab version does not change.

### 2. One cascade is the old path

A frame of one cascade runs the code it ran before: the same pipelines, passes, zones,
uniforms and goldens. Everything below is built by the first frame that splits the map
(or by a warm-up that asks, `PrecompileRequest::with_cascades`).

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

### 5. Far cascades are kept

- The first cascade is drawn every frame.
- A far cascade's box is 20 % wider than its slice needs (`FAR_MARGIN`), and the map is
  kept while it stays valid.
- It is **lost**, and drawn at once, when the box no longer holds the slice, the sun
  turned about 3 degrees, or the settings changed.
- It is **stale** when the camera used half the margin, the sun turned about 0.1 degree,
  or a caster over its box changed (the casters' state hash, as the lamps' maps do).
  At most one stale map is drawn a frame, the oldest first.
- `PcFrameTimes::cascades_drawn` and `cascades_kept` count them. Each map has its own GPU
  zone (`cascade 0` to `cascade 3`).

A moving caster far away therefore updates its shadow every second or third frame.

### 6. Casters

- Each caster goes into the maps whose box it may shade: its bounding sphere against the
  box along the light. The triangles are transformed once and shared.
- With a normal bias the pull is in texels of each map, so the triangles are per map.
- The key that drops every map holds the tile size, the count, the splits, the field of
  view, the aspect and the normal bias. A caster's state holds its geometry, pose, matrix,
  cutout settings, the revision of each cutout texture and how textures are sampled; a
  cutout read from a render target counts as changed every frame.
- A caster no drawn map needs is still counted as still (`SunCasters::see`), so the kept
  triangles survive.
- Issue #370 will mark underground faces in the bake. `world_triangles` is where they are
  left out.

### 7. Reading them

- **Base tier**: a second composite (`shadow_map.wgsl` with its params grown, plus
  `shadow_cascades.wgsl`), with contact hardening, the height fade, and the distance, fog
  and edge fades of the one-map composite. The edge fade applies to the last cascade only.
- **Linear tier**: a variant of the linear shaders (`linear::Maps { cascades }`, also for
  the toon and linear-blend twins) whose `sun_visible` reads the atlas. The linear tier
  has no contact hardening, as with one map.
- Translucent receivers, lamps' maps, render targets and MSAA behave as with one map.
- The debug view paints each cascade: red, green, blue, yellow.

### 8. Editor

Scene settings › Shadows has Cascades and Split, and shows the texel size in cm at the
near and far end from the scene camera. The Scene view's shadow debug view paints the
cascades.

## Measured

(Filled by the evidence run; see `docs/TESTING.md`, "Sun shadow cascades".)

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
