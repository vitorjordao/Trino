# ADR 0025: Shadows per tier

Status: accepted (October 2026, GitHub #57)

## Context

Trino lit a draw with a directional light, an ambient term, fog, local lights (ADR 0010)
and AO (ADR 0014), but cast no shadows. Every game faked them by hand:

- Solid Eleven shipped `player_shadow.glb` and `blob.glb` and drew them under each player
  and the ball, dropping them for far players to save N64 time.
- castle64 drew a disc model under the player at a hand-tuned height. Discs like it
  z-fought the floor on the N64's 16-bit-precision depth (Plan & Party issue #18).
- Plan & Party wrote its own PC-only shadows.

The targets afford very different things. The N64 can draw a textured quad for almost
nothing but cannot render a depth map. The 3DS has a stencil buffer and a vertex shader
that can flatten a mesh. The PC and the Web can afford a shadow map.

## Decisions

### 1. One caster model, three tiers (`Caps::shadow_tier`)

`trino_core::shadow::ShadowTier` is `None < Blob < Planar < Map`:

| Target | Tier | What a caster draws |
|---|---|---|
| N64 (both RAM tiers) | `Blob` | a soft disc on the receiver under it; up to `Caps::max_planar_shadows` (2) `Mesh` casters a frame are projected instead |
| 3DS, New 3DS | `Planar` | its mesh flattened onto the receiver along the light, drawn once per pixel (stencil) |
| PC native, Web | `Map` | a depth map from the light, filtered (PCF), on every surface |

- A game describes each draw once with `ModelParams::shadow: ShadowCast`:
  - `None`: nothing (the default, so existing draws are unchanged).
  - `Blob { radius }`: a blob on every tier.
  - `Mesh`: the shape wherever the tier draws shapes. On the Blob tier, the frame's first
    two are projected and the rest cast nothing (`ShadowStats::over_budget` counts them).
  - `Auto { blob_radius }`: the shape where the tier draws shapes, otherwise a blob
    (none at radius 0, for a character's limbs when its body casts the blob).
- The effective tier is the lowest of `Caps::shadow_tier`, the game's
  `ShadowSettings::tier_max` and the PC quality preset's cap. On the native profile,
  `shadows: Off` caps the tier at `Planar`: casters stay grounded, and no map pass runs.
- The PC's console profiles draw the console's tier: blobs on `n64`, planar shadows on
  `3ds`. The editor's Game view, the goldens and the budget therefore show what the
  console shows.

### 2. API

- `Renderer::set_shadows(Option<&ShadowSettings>)` sets `tier_max`, `map_size` (0 = the
  preset's), `distance`, `softness` and `color`. Alpha is the strength. `clamped()` keeps
  the settings in range.
- `Renderer::set_shadow_receivers(&[ShadowPlane])` sets the surfaces blob and planar
  shadows land on: rectangles on planes, at most `MAX_SHADOW_PLANES` (32).
  `ShadowPlane::top_of(min, max)` is the top of a box. `ground(y)` is an endless floor.
- Both are cleared at `begin_frame`, like AO, so shadows never leak from one game or step
  into the next. Both have default no-ops. Like every earlier `ModelParams` field,
  `shadow` does not bump `GAME_API_VERSION`: a core change already needs a restart.
- A caster's shadow goes onto the nearest receiver below its bounding-sphere center whose
  rectangle it is over, and is cut to that rectangle. The Map tier ignores receivers: the
  map shades every surface.

### 3. Depth-safe placement, not hand-tuned lifts

Blob and planar triangles lie exactly on the receiver plane and are moved
`SHADOW_Z_STEPS` (4) steps of the target's depth buffer toward the camera
(`shadow::shadow_z`). The step comes from the target's `Caps`:

- `depth_bits` and `depth_mantissa` describe the buffer.
- On the N64 they describe the RDP's 18-bit compressed z (11 mantissa bits), whose step
  grows toward the far plane. `Caps::depth_step` returns that step at any z.

The offset is invisible near the camera and still beats the buffer's precision far away.
The PC test `blobs_show_at_every_distance_on_a_large_floor` checks blobs from 4 m to 120 m
on one floor. In ares, the self-test's `shadows golden frame` step dumps
`tests/golden/n64/shadows_far.png`: the same floor at 1/128 scale on the console's own
z-buffer. No blob fights the floor.

### 4. The tiers' backends

- **Blob, N64:**
  - A cast is queued (`PendingBlob`). It is built in `flush_shadows` after the batch's
    opaque draws, so the RSP draw path keeps its I-cache locality.
  - Each blob is four corners projected on the CPU and two textured triangles through
    `trino_3d_shadow` + `trino_tri_tex`. The 32×32 I8 falloff texture is made once per
    softness.
  - The mode is blended, z-tested and never z-written, so blobs need no sort among
    themselves.
  - Cost on ares (the `shadow cost` step: 22 casters, frame time less its vsync wait,
    with and without blobs): **103–113 µs per blob** over two builds and both RAM tiers
    (code layout moves it).
    `N64_COST::us_per_blob` = 111 µs. The 22-blob frame is ~14.7 ms. The step fails past
    33.3 ms, so a Solid Eleven crowd keeps 30 fps.
- **Planar, N64:**
  - At most two casters a frame. The caster's mesh goes through the CPU T&L with the
    flattening matrix (`planar_matrix`: the ray–plane intersection along the light) and
    is drawn with `trino_tri` in the shadow color.
  - Overlaps blend twice. The N64 has no stencil, and two casters rarely overlap.
- **Planar, 3DS:**
  - The GPU T&L flattens the mesh with its uniforms when the mesh has a GPU copy and the
    shadow lies wholly past the near plane. Otherwise the CPU path clips it.
  - The stencil draws every pixel once: the receiver's quad marks, the shadows draw on
    the mark, the quad unmarks. Two overlapping shadows darken once, as one shadow.
  - Through the shim's `trino_3d_material` flag bits 9–13 (a shadow, its stencil part,
    the blob texture) and `trino_shadow_blob`, four arguments at most (ADR 0002).
- **Map, PC native and Web** (`renderer/shadow_map.rs`, `shadow_map.wgsl`):
  - `shadow::map_fit` fits an orthographic box from the light over the camera's first
    `distance` meters and the casters above it. The box moves in whole texels, so
    shadows don't shimmer as the camera moves.
  - The casters' posed world triangles are drawn into a `Depth32Float` map. A
    fullscreen composite then reads the scene's depth (MSAA and a render scale
    included) and rebuilds each pixel's world position and normal.
  - The position is pushed off its surface along the normal, further the more the
    surface slopes away from the light, and compared against the map (minus a depth
    bias) with bilinear PCF taps.
  - Shadowed pixels blend toward the shadow color. The blend fades toward the shadow
    distance, the map's edge and the fog, and on surfaces turning away from the light,
    which the lighting already darkens.
  - The quality preset sizes the map (1024 on Low, 2048 above) and sets the taps (2×2,
    3×3, 4×4). The pipelines are built on the first frame with a mapped caster, so the
    console profiles and games without shadows never pay for them.
  - On the Web this is the same renderer (WebGPU, or WebGL2 through its depth sampler
    binding).

### 5. Debug views: `ShadowView` and `TRINO_SHADOWS`

- `PcRenderer::set_shadow_view(ShadowView::{Game, Off, Debug})`:
  - `Game` (the default): as the game sets them.
  - `Off`: none.
  - `Debug`: the game's settings, or the defaults when it set none, in a loud magenta at
    full strength.
- A game window reads `TRINO_SHADOWS=off|debug`. Headless renderers ignore it.

### 6. Authoring: scenes v7, prefabs v5, TSCN v5

- `Environment::shadows: Option<ShadowsDef>`. Every field defaults, so `shadows: Some(())`
  is valid. `enabled: false` keeps the tuning and draws none.
- `Entity::shadow: Option<ShadowComponent { cast, radius, receive }>`.
  - `cast: None | Blob | Mesh | Auto` (default `Auto`), `radius` 0.5 m by default.
  - `receive: true` makes the top of the entity's box a receiver. The box is its
    collider (where things stand), or else its model's bounds as drawn. A receiver with
    neither warns.
  - Prefab parts carry their own component, so a character prefab casts and its
    particles don't.
- Older files migrate with no shadows (v6 → v7, v4 → v5). A scene without the block
  writes nothing new.
- Codegen exports `pub const SHADOWS: Option<ShadowSettings>` and
  `pub const RECEIVERS: &[ShadowPlane]`, plus each node's `shadow`.
- TSCN v5 adds 16 bytes of environment and 28 bytes per node: the cast and its radius,
  the receiver flag, center and half sizes. `BakedScene::shadows()` and `receivers()`
  read them back. Games load either form with
  `set_shadows(SHADOWS.as_ref())` + `set_shadow_receivers(RECEIVERS)`. The showcase and
  `apps/pc`'s scene player do this.

### 7. Budget and CLI

`trino_scene::budget::estimate` plans every cast as the target's renderer would. That
covers the tier, the N64's planar budget and the casters past it. The estimate reports
`FrameBudget::shadows { tier, casters, blobs, planar, mapped, over_budget, receivers }`
and adds the blobs' time to the N64 CPU estimate.

- `cargo xtask scene budget` prints a `shadows:` line per platform. `--json` adds a
  `shadows` object.
- The editor's Game-view HUD and Inspector › Shadows show the same lines.
- `scene_budget.rs` checks the estimate against the PC renderer's own counters on the
  N64 profile.

### 8. Editor

- **Inspector › scene settings › Shadows:** on/off, best tier, distance, softness, color,
  map size, reset. Under them, each console's and the PC's line from the budget.
- **Inspector › entity › Shadow** (from Add component): cast, radius, receive, and what
  each tier draws for this entity. A bare collider gets a receiver; a model gets a
  caster.
- **The Game view previews each platform's tier live** through its profile buttons. The
  Scene view draws the native tier.
- **The Scene view's shadow mode** is in the toolbar (the sun-on-horizon button) and in
  View › Shadow view: "Shadows: as tier / off / debug". Debug also outlines every
  receiver's rectangle and every caster's bounds in the debug color.
- **Hooks:** `TRINO_EDITOR_SHADOWS=tier|off|debug` and `TRINO_EDITOR_INSPECT=shadows`.

### 9. The games

- **castle64:** the player's torso casts `Auto(0.4)` and its limbs cast `Auto(0)`, onto
  the top of the solid under the player. That is a blob on the N64, the body's shape on
  the 3DS, and the map on the PC. The `c64_shadow` disc and its generator are gone.
- **Solid Eleven** (`part_shadow`), onto the turf:
  - On the PC native look (`Detail::Full`), every part and the hair cast their shape
    into the map.
  - On the consoles, a near player's pelvis casts a blob. A far player casts none, as
    before, which keeps the N64 match frame where it was.
  - The ball casts its shape on the hi-fi look and a blob otherwise.
  - The hand-made `player_shadow` and `blob` models are gone.
  - The football template's N64 match frame stayed where it was: 31.0–31.7 ms on ares
    over two builds against main's 32.1 ms, within layout noise (no win is claimed).

### 10. Phases 4 and 5: evaluated, not built

- **An RSP shadow command (`TrinoCmd_DrawShadow`).**
  - An RSP draw still costs the CPU ~90 µs per call (`N64_COST::us_per_rsp_draw`, from
    Solid Eleven's parts). A blob costs 111 µs, so moving blobs to the RSP would save at
    most ~20 µs each, ~0.5 ms for 22 blobs.
  - That is not worth a new overlay command and its oracle. Only the N64's two planar
    casters would gain more, and those are rare hero draws.
  - `rsp_check` needs no change. The caster's own draw stays on the RSP fast path, and
    its shadow is a separate CPU draw: `ModelParams::shadow` plays no part in
    `rsp_eligible_mv` or the RSP memo.
  - Revisit if a game needs many projected shapes on the N64.
- **Baked static shadows** (vertex colors of static receivers, as baked AO does):
  complementary and zero-cost at run time on the consoles. It needs scene-level baking
  (receiver models per instance), which ADR 0014's follow-up already lists. It is left
  as that follow-up.

### 11. Tests

- Core unit tests:
  - the planar matrix against a ray–plane reference;
  - the depth offset against every target's precision, the RDP's compressed steps
    included;
  - blob placement and cutting, receiver clipping, the map fit, tier planning.
- PC goldens per tier: `shadows_native.png`, `shadows_n3ds.png`, `shadows_n64.png`. Probes
  check that the ground darkens under each caster on every tier. Other tests cover the
  3DS's draw-once overlap, the quality caps, MSAA and render scale, and the views.
- The `shadows` self-test step on the PC, in ares (both RAM tiers) and Azahar (both
  models). It checks a darker floor where the post's and the ball's shadows land, and an
  unchanged open floor. ares also runs `shadows golden frame` and `shadow cost`. The
  browsers run the step too; its pixel probes are skipped there (no synchronous
  `read_pixel`), and the castle64 golden frame holds the map's shadow.
- Scene v7, TSCN v5 and codegen round trips; the budget against the renderer and the
  CLI; an editor kittest plus the layout audit at 960×600 and 1600×940.

### 12. Contact hardening and distance attenuation (2026-10-19, GitHub #86 item 9)

Issue #86 asked for "smooth projected soft contact shadows with distance attenuation" on
the PC and the Web, blobs kept on the consoles. The audit found most of it done by this
ADR: the Map tier already shadowed Solid Eleven's players and ball by their shapes (PCF),
and the blob already faded and shrank with its caster's height (§4: to 60 % and nothing at
`4·radius + 1` m). What was missing was the map's dependence on height: a shadow as sharp
and dark 2 m under a ball in the air as under a boot.

- **Two fields on `ShadowSettings`, plain `f32` (no `Option`: the N64 pitfall):**
  - `soft_growth`: how much the soft edge widens per world unit between caster and
    receiver along the light. Unitless (the light's apparent size), so it holds at any
    drawing scale.
  - `fade_distance`: the caster–receiver distance at which the shadow is gone, world
    units (a game drawn at 1/64 multiplies it, as it does `distance`). Linear fade.
  - Both 0 by default: **every existing frame is unchanged**. All twelve frames
    `crates/platform-pc/tests/shadows.rs` writes (every tier, MSAA on and off, a 0.6
    render scale, the quality cap) are byte-identical to the same test built from the
    base commit in a separate worktree on the same GPU (2026-10-19). The goldens
    themselves can't prove it: they were blessed on another machine and differ from
    this one's frames by driver noise on every tier. `clamped` turns NaN and negatives
    into 0, caps `soft_growth` at 4, and lets `fade_distance` be infinite.
- **The map composite (`shadow_map.wgsl`), PCSS-lite:** only when either field is set
  (a uniform branch):
  1. *Blocker search,* after the even filter ran: nearest reads of the map's depth (no
     comparison) on a sparse 4×4 grid as wide as the filter may grow, plus, where the
     even filter found shade, at its own taps (so the two agree on thin casters). Lit
     ground far from every caster pays 16 reads and nothing else. Texels count when they are in front of the receiver by
     more than a texel's depth per texel off center (a receiver sloping up to 45° to the
     light never finds itself).
  2. Their mean depth gives the distance to the receiver along the light, world units
     (`fit.depth` converts map z).
  3. The filter radius grows by `soft_growth · dist / 2` (uv: `/ 2·fit.radius`), up to
     three times the preset's taps per side 2.5 texels apart (Low 6, Medium 9, High 12
     per side). The tap count follows the radius, so bilinear compares never leave gaps.
  4. The shadow's strength is multiplied by `1 − dist / fade_distance`.

  Without a blocker found, the pixel keeps the even filter at full strength (ADR 0025's);
  with both fields 0 the shader runs only the old arithmetic and a `× 1.0`.
- **Cost:** Solid Eleven at 1920×1080 with 4× MSAA and SSAO on the Renoir iGPU
  (`solid_eleven_shots pc_frame_time`, the day match): 9.24 ms off, 10.16 ms on in the
  quietest pair of six runs, so about +0.9 ms (the machine was loaded, runs spread
  9–17 ms). A first version that searched every pixel's even-filter taps too cost about
  twice that.
- **WebGL2:** naga has no GLSL for a `textureLoad` of a `texture_depth_2d`, and a
  sampler-less read of a depth texture reads 0 under wgpu's GL backend. `MapPass::new`
  binds the map a second time as an unfilterable float texture (binding 5) and reads it
  through the nearest sampler (binding 6), as `depth_as_float` does for the scene depth
  (`map_read_as_float`; `webgl2_shaders_translate_to_glsl_es_300` checks both the
  rewrite and that the raw read fails). Verified at run time once, with castle64's player
  shadow temporarily opted in: `cargo xtask test web --browsers chromium` drew the same
  softened shadow on WebGL2 (SwiftShader) and WebGPU (a read of 0 would have faded it
  out). MSAA needs nothing new: the composite still
  reads the scene depth's first sample, and the map is single-sampled.
- **Blobs:** `fade_distance`, when set, replaces the `4·radius + 1` reach
  (`ShadowSettings::blob_fade`); 0 keeps it bit for bit. Still one division per blob,
  no new state per frame, no `Option` read. `soft_growth` does not apply to blobs (the
  blob texture's falloff is the softness).
- **Planar (3DS):** unchanged. A per-caster alpha by height would be cheap, but it moves
  the Azahar goldens; left as a follow-up if a game asks.
- **Authoring:** `ShadowsDef` gains both fields (optional, defaulted, not written when
  0; no scene version bump) and codegen writes them. **TSCN v5 does not carry them**: a
  baked scene gets 0 and 0 (ADR 0025's look), and changing that is a TSCN version bump,
  left as a follow-up with the editor's Inspector fields.
- **Solid Eleven opts in** (`soft_growth: 0.12`, `fade_distance: 7 m × WORLD`): its ball
  in the air casts a softer, fainter shadow the higher it flies. Only
  `solid_eleven_match_native.png` moved (0.5 % of pixels past 8/255) and was re-blessed;
  castle64, the showcase and every console golden stay as they were.
- **Tests:** `a_blob_fades_and_shrinks_with_its_casters_height`,
  `contact_settings_clamp_and_default_to_the_old_look` (core);
  `contact_shadows_harden_at_contact_and_fade_with_height` (a cube on the floor, then
  0.5 and 2 up: the shadow darkens the floor by 73 / 59 / 17 luma levels and its edge
  widens 0.21 / 0.27 / 0.39 m on RADV, 0.43 m at 2 on lavapipe; with both fields 0 the
  same probes read 87 and 0.145 m at every height) and
  `contact_shadows_hold_with_msaa_and_a_render_scale` (PC GPU, RADV and lavapipe); the
  uniform layout and the WebGL2 rewrite (render-wgpu unit tests).

### 13. A bias along the caster's normals (GitHub #308, map tier)

A game brought over from an engine that pulls its shadow casters in along their normals has art
judged under those shadows: a post thinner by a few texels, a soft edge that starts inside the
silhouette. `ShadowSettings::normal_bias` gives that shadow, in texels of the map. 0 is the default:
nothing below runs and the frame is the old one byte for byte.

- **The law** (`shadow::caster_pull`): a vertex moves inwards along its own unit normal by
  `normal_bias · texel · (1 − max(N·L, 0))`, `texel` the map's texel in world units and `L` toward the
  sun. A face square to the sun stays; the edge the sun grazes moves by the whole bias. An upright
  cylinder of radius `r` texels under a sun at 45° casts a width of
  `2 · max over θ of (r − s·(1 − cos 45°·cos θ))·sin θ`, `s` the bias.
- **One number.** Where another engine multiplies its bias by its filter's radius, the game passes the
  product.
- **What the sun doesn't see is left out.** A one-sided draw's triangles that turn away from the sun
  (`shadow::faces_light`) don't go into a biased map: whole, they would give the shadow back the width
  the lit side lost. So a one-sided sheet whose back is to the sun (a ceiling with no roof on it)
  casts nothing: draw it double sided. A double-sided draw keeps them, pulled by the same law: past the grazing edge
  the pull is the whole bias, so the two sides meet.
- **The receiver isn't moved then.** Without a bias, the point that asks the map steps a texel along its
  normal. With one, that step is off, on the composite and on the linear tier: both together would move
  the shadow's foot. The depth bias stays.
- **A slope is let gain the depth the filter reaches instead** (`lit::ShadowLookup::rise`, the same in
  `linear.wgsl` and `shadow_map.wgsl`). The compares all ask with the point's own depth, and the farthest
  reads a texel `(taps − 1)/2 · spacing + 1` texel away, where a sloping floor is that much nearer the
  sun. The light pass's bias (1.5 texels of slope and one of depth) covers a hard edge and not a soft one:
  at High, softness 160 and a sun 60° off the normal the filter needs about 6.8 texels of depth and has
  4.9, and the floor streaked. What is missing is added to the depth a caster must be in front by, per
  pixel, from the slope's own two components. The contact-hardening search and its wider filter take
  theirs too. The widths above don't change (the same to a thousandth of a texel, hard and soft), and
  behind a wall 4 texels thick the shadow still starts at its foot.
- **Known, with a bias and a wide filter under a low sun:** the depth let gain is the farthest compare's, for
  every compare, so a caster's shadow starts that much behind its foot. Read from the formula, not
  measured: some 17 texels of depth at High, softness 160 and a sun 75° off the normal across the map.
  With `soft_growth` g the filter widens with the distance, and past `0.5 · g · (|tan x| + |tan y|) = 1`
  (the sun's slope along the map's two axes; g 0.5 at 75° across it) the shadow is lost until the filter
  reaches its widest. A slack per compare would end both.
- **Known, without a bias:** High with a softness from about 160 up shadows a floor by itself from 45° on
  (up to 33/255 at 255, at 512 texels), and so does contact hardening from 60° on. It was so before this
  section and the default picture is not touched here.
- **Every caster:** baked, posed (the normal is the posed one), instanced and dynamic meshes, under any
  scale. A mesh without normals keeps its size. Its triangles are placed on the CPU,
  once for a still one (§14).
- **Too thin.** A shape thinner than twice the pull turns inside out: a cylinder needs a radius above
  the bias. Hard normals (a box's) pull its faces apart at the edges, by less than the bias.
- **Not for** the marked lamps' maps (ADR 0084), planar shadows and blobs, which ignore it. TSCN doesn't
  carry it, as §12's fields; scenes (`normal_bias`), codegen and the Inspector do.
- **Tests:** `crates/platform-pc/tests/caster_bias.rs` measures the widths against the law, in texels, and holds a
  lit floor to the picture without shadows at every filter, up to 75°.

### 14. Still casters stay on the GPU (GitHub #308, map tier)

The map's casters were placed in the world on the CPU, unindexed and uploaded every frame, whether they
moved or not. A bias (§13) added a normal per vertex and a test per triangle.

- **A caster is its state** (`shadow_map_frame`): the mesh and its revision, the matrix, the posed joints
  and what cuts its holes (submesh, texture and how it is sampled, scroll, cutoff). Under a bias also the
  direction to the sun, the pull's reach in world units and whether both sides cast. All of it as bits, compared
  whole; a hash only finds it.
- **Still means the same state for 8 frames in a row.** Such a caster is placed once more, into a span of a
  kept buffer (`sun_casters.rs`), and costs a comparison from then on. Any other goes into the frame's own
  buffer, written whole, as before. A posed caster is posed each frame to know its joints, and placed only
  when they changed.
- **What moves in steps is not still.** A simulation at 60 Hz on a screen of 120, or at 50 Hz on one of 60, shows
  a mover the same in two frames running. With two frames for a rest, each of its places was kept and never
  used again. Movers of up to 8 frames a step (30 Hz at 240) never touch the kept buffers; a slower one
  leaves its places soon (Holes, below).
- **The same map.** The vertices come from the same functions, and a depth map holds the nearest whatever
  the order, so the picture is the old one byte for byte.
- **The texel stays.** `map_fit`'s box depends on the lens, the picture's shape, the distance and the map's
  size, never on where the camera is or looks, so `normal_bias · texel` is bit for bit the same while a
  camera walks and turns. A lens that zooms, a sun that travels and, under dynamic resolution, a scene
  size whose shape rounds to another change every biased caster: those frames cost what they did. Without a bias
  none of them is in the state.
- **Holes.** The kept buffers are blocks, each with a list of free runs that join again. The first has 64 KB and
  each new one is as big as all before it, up to 1 MB: blocks of 1 MB from the start put a small page's peak over
  the Web's ceiling (`tools/web-test/memory.mjs`). An empty block is freed. Every 64 frames, casters unseen
  for 8 times the frames they were of use go (600 at most: one never used again goes at once), and when more
  than half of what is held (past 1 MB) is holes, the emptiest block is given up and its casters move to the
  others. 600 frames without a map free it all.
- **Memory.** 36 bytes a solid triangle, 72 a cut one: what the frame's buffer held, once for every caster
  that rests. `MemoryPolicy::shadow_casters` bounds it (64 MB; 16 MB under `SAVE`, the Web); a caster past it
  is sent each frame and asks for room again after 32 to 63 frames, not all in the same one. The frame's buffer shrinks after 64 frames four times too big. Both are in `VideoMemory::buffers` and
  `allocations`, so the Web asks the GPU whether it had room. After a refusal (`forget_gpu_meshes`) nothing is
  kept any more: it would come back 8 frames later and, if it was what had no room, take the page down one step
  of its ladder after another (ADR 0091 §1). A renderer that takes over keeps casters again.
- **Draws.** Neighbors in a buffer join: a level kept in one go is a draw per block. One whose casters leave and
  enter the box splits into more (`PcFrameTimes::caster_draws`; `caster_bytes` is what was sent).
- **Always sent:** dynamic meshes (`draw_mesh`: the game writes them each frame), and a caster whose holes scroll.
- **Not chosen: a depth shader over the resident meshes.** It would take the vertex work off posed casters too, but
  the GPU's sums round otherwise than the CPU's (another map), the faces a biased map leaves out are chosen by
  three normals no corner of the resident stream holds together, each run of equal meshes is a draw, and
  with the GPU T&L off, or a mesh that goes up with its first draw in view, a caster behind the
  camera has no resident mesh.
- **Measured** (`crates/platform-pc/tests/sun_casters_bench.rs`: 360 still casters, 12 posed ones, 1080p, release,
  the render thread's CPU for the whole frame, median):

  | Case | Before, ms | After, ms | Before, KB a frame | After, KB a frame |
  |---|---|---|---|---|
  | no shadows | 0.22 | 0.32 | 25 | 25 |
  | map | 1.74 | 0.96 | 6 413 | 1 160 |
  | map, `normal_bias` 1 | 5.66 | 1.52 | 3 219 | 593 |
  | the same, every caster moving | 5.62 | 5.75 | 3 219 | 3 219 |
  | the same, moving every second frame | 5.55 | 5.73 | 3 219 | 3 219 |
  | the same, a lens that zooms | 5.59 | 5.73 | 3 208 | 3 208 |
  | still, room for a third (`shadow_casters` 1 MB) | 5.56 | 4.14 | 3 219 | 2 228 |
  | still, room for next to none (64 KB) | 5.56 | 5.77 | 3 219 | 3 163 |

  Median of three alternated rounds on a busy machine: one case moved by up to 0.9 ms from round to round, so
  only the still rows and the one with room for a third say anything. What is still sent in rows two and three is the 12 posed casters, and
  those that come into the box as the camera turns. Moving every second frame held 70 MB of buffers with two
  frames for a rest, and holds 4 MB (the frame's own) with 8.

- **Tests:** `crates/platform-pc/tests/sun_casters.rs` counts bytes, changes each part of the state alone and holds every frame to a
  renderer that keeps nothing; the store's own accounts are unit tests.

### 14. Cascades (issue #379)

The map tier can split the view into up to four maps in one atlas. One cascade, the
default, is everything above, unchanged. See ADR 0135.

## Consequences

- Every caster gets grounded on every target with one component and one setting per
  frame. Games stop shipping disc models and tuning lifts.
- The PC's console profiles are honest previews: what the editor shows on `n64` is what
  ares draws.
- N64 cost is linear and known: 111 µs per blob in the budget. Projected shapes are
  capped at two a frame.
- Follow-ups:
  - baked static shadows;
  - cascades on Ultra;
  - receivers other than horizontal box tops in the editor (the API takes any plane);
  - an RSP shadow command if the N64 ever needs more projected shapes;
  - contact hardening (§12) in TSCN and the editor's Inspector, and a height fade on the
    planar tier.
