# Cookbook: what to use, and how

Decision tables ("I want X → use Y, because") and short recipes. Every code block under a
`snippet` marker is copied from the engine's own sources (castle64, the showcase, Solid
Eleven, the project template, the core's tests): `cargo test -p xtask --test
doc_snippets` fails when a block and its source drift apart, so what you read here is what
compiles and runs today. The marked lines sit between `// snippet: <name>` and `// snippet:
end` comments in the file the marker names.

New to the engine? Start with [LEARNING_PATH.md](LEARNING_PATH.md). Looking for what
exists? [FEATURES.md](FEATURES.md).

**Recipes:** [sprite and text](#draw-a-sprite-and-text) ·
[a model](#draw-a-model-with-modelparams) · [camera and light](#camera-and-light-every-frame) ·
[sound and music](#play-a-sound-and-music) · [input](#read-input) · [saving](#save-progress) ·
[a scene](#load-a-scene-at-run-time) · [character controller](#move-a-character-with-the-controller) ·
[push a body out](#push-a-body-out-of-what-moved-into-it) ·
[animation graph](#play-an-animation-graph) · [UI screen](#drive-a-ui-screen-from-code) ·
[Localizer](#translate-with-localizer) · [per platform](#behave-differently-per-platform) ·
[fixed step](#run-a-simulation-at-a-fixed-step) · [timers and sequences](#timers-and-sequences-as-data-what-a-coroutine-becomes) ·
[checkpoints](#a-checkpoint-is-a-copy-of-plain-state) ·
[a curve and a gradient](#shape-a-value-over-time-with-a-curve-and-a-gradient) ·
[balance tables](#tune-the-balance-of-a-running-game) ·
[a trail, a line or a rope](#draw-a-trail-a-line-or-a-rope) ·
[the Web build's page](#give-the-web-build-its-own-page) ·
[golden frames](#compare-a-frame-with-a-committed-picture)

---

## Decision tables

### Drawing

| I want… | Use | Because |
|---|---|---|
| a HUD, a counter, a menu background | `draw_sprite`, `draw_text`, `fill_rect` after the last 3D draw | screen space, drawn at the output resolution after the render scale and post |
| a title with tilted, bouncing or outlined letters | `draw_text_fx` with a `TextFx` and one `GlyphPose` per glyph | `draw_text`'s layout, nothing allocated; consoles draw the plain text |
| 2D cut to a rectangle (a list, a minimap, a portrait) | `set_scissor`, nested with `Rect::intersection` of `scissor()` | PC and Web; `Caps::scissor` says where |
| a slanted panel, a speech bubble tail, a radial gauge | `draw_triangles_2d` with a list of `Vertex2d` | screen space in paint order with the other 2D; PC and Web (`Caps::triangles_2d`) |
| a menu with focus, pad/mouse/touch, translations | a `ui/<name>.ui.ron` screen with `ScreenBlob` + `Ui<N>` | laid out per target (safe area, 3DS touch screen), checked by `ui check` |
| a smooth card or icon, turned or at a size other than its own | `SpriteParams::filter: TexFilter::Bilinear` | PC and Web; stays inside `region`. Leave one transparent texel, in the shape's color, around it inside the region: the quad's own edge is a hard cut |
| a 3D object | `draw_model` with `ModelParams` | the core's T&L and each platform's hardware path; a surface is data |
| one object placed by a matrix (a hierarchy) | `draw_model_matrix` | parents multiply matrices; no per-part `Transform3` |
| a crowd of the same mesh | `draw_model_instances` (`_with` for palettes) | one instanced call on the PC and the Web, a loop elsewhere, no backend code |
| a recolored copy (kits, teams) | `ModelParams::palette` over color slots | one mesh, slots 1–4 recolored per draw (the N64's RSP too) |
| a sprite that faces the camera in the world (coins, smoke) | `draw_billboard`, `ParticleSystem` | z-tested and fogged; on the N64 a billboard is far cheaper than a 3D mesh |
| lighter meshes of a model far away | `lods` on the model in the manifest and `lod: Auto` in the scene | the bake makes them, each within an error in metres, and draws each from where that is a pixel ([ASSETS.md](ASSETS.md)) |
| a far object at almost no cost | a LOD chain ending in an impostor (`model.lod`) | one billboard per view, baked by the engine |
| geometry made while the game runs that then stays as it is | `draw_mesh` of `mesh.kept(id, version)` | sent once; another version sends it again (ADR 0095) |
| geometry the game writes every frame | `draw_mesh` (`DynamicMesh`) | PC and Web only for now (`Caps::max_dynamic_vertices` is 0 on the consoles) |
| a character posed by your own code (no clip, a solver, squash and stretch) | `push_joint_pose` with one matrix per joint, its answer in `ModelParams::anim` | the GPU moves the vertices, and shadow, lights, submeshes and instances follow; PC and Web (`None` on the consoles) |
| a sword swipe, a comet tail, a rope, a laser (`LineRenderer`, `TrailRenderer`) | `RibbonWriter` + `Trail` / `Rope`, then `draw_mesh` | a width curve and a gradient along the strand, camera-facing or flat, round corners and ends, no allocation per frame; PC and Web only, like every dynamic mesh |
| a picture the game paints or loads while it runs (`Texture2D.SetPixels`) | `write_texture` with a version, every frame | PC and Web only (`Caps::max_runtime_textures`); the same version uploads nothing |
| a mirror or a stadium screen | `begin_target` / `end_target` | PC and Web only for now (`Caps::max_targets`) |
| bloom, a tonemap, a grading LUT | `set_post` (+ `grading` on assets for the consoles) | the Full tier on the PC and the Web, baked into colors on the consoles |
| lamps, torches | `LocalLight` + `set_local_lights` each frame | per pixel on the PC, per vertex on the consoles (2 on the N64) |
| the lamps of a level, more than a target draws | the `light` component on scene entities + a `LightPicker` each frame (`pick`, `apply`) | the 8, 4 or 2 that matter from the camera, without flicker; they follow their entities (ADR 0088) |
| the look of a linear, HDR scene (a bright sun, a three-color ambient, a shadow that takes only the sun) | `set_linear_light` (a scene's `linear_light`) + `set_post` with a tonemap | per pixel on the PC and the Web; the consoles keep `Light`, so set both |
| faint panels, glows and glass that look as in a linear renderer | `set_linear_blend(Some(&LinearBlend::ALL))` (a scene's `linear_blend`), or one class of it | PC and Web; without post, group draws of one space (each change splits the pass); with post, draw the HUD after the 3D (one drawn before the last 3D in view changes when that model leaves it) or use all three; the consoles need their own alpha |
| metals that show the sky, and a sheen on faces seen edge-on | `LinearLight::reflection` (a scene's `linear_light` with `reflection: 1.0`) + `gloss` and `metal` in the material | the PC and the Web, under the linear light only |
| a stronger rim, and metals with the highlights of the glTF model | `linear_light` with `grazing: 1.0` (under a `reflection`) and `metal_shine: 1.0` | the PC and the Web, under the linear light only |
| a torch or a lamp whose light a wall stops | `Renderer::set_light_shadows(&[LightShadow::of(&torch)])` beside `set_local_lights`, `ModelParams::shadow: ShadowCast::Mesh` on what casts; at the load, `precompile(&PrecompileRequest::EVERYTHING.with_linear(LinearPasses::of(&light).with_lamp_shadows()))` (and `.with_linear_blend(blend)` for a game that calls `set_linear_blend`) | the PC and the Web, under the linear light only, two lamps at once |
| a shadow under a character | `ModelParams::shadow = ShadowCast::Auto { .. }` + `set_shadow_receivers` | a map, a planar shadow or a blob, by tier; blobs need a receiver |

### Game state and content

| I want… | Use | Because |
|---|---|---|
| the player, enemies, timers, scores | plain fields and fixed arrays in your `Game` struct | no allocation, snapshots and hashes are one pass, hot reload keeps it; see [ENTITIES.md](ENTITIES.md) |
| a simulation tuned at a fixed step (`FixedUpdate`), drawn smoothly at any frame rate | `FixedStep` + interpolation by `Steps::alpha` | integer time: the same `dt` series gives the same step counts on every target, with a cap on catch-up |
| random numbers that decide what the game does | an `Rng` field of the state, hashed with `hash_into`, used only inside the step | the same sequence on every target; a replay, a rollback and a checkpoint restore it |
| random numbers that only decorate (sparks, shake) | another `Rng`, outside the state and the hash | drawing one more spark cannot change the next roll of the simulation |
| a coroutine, `Invoke`, `WaitForSeconds` | a `Timer` or a table of `(duration, beat)` rows and a cursor in your state | plain data: snapshots, hashes and replays take it |
| respawn at a checkpoint, retry, rewind | a copy of the plain-state struct | the whole sim state is `Copy`, the generator included |
| objects that come from an authored scene | `EntityStore<N>` filled from `SceneNode`s | generational handles, tags, LOD, colliders, sounds; see [ENTITIES.md](ENTITIES.md) |
| a value the level designer sets per object (a speed, a link to another object) | `props` on the scene entity → `BakedScene::props(node)` or `PROPS` from `scene export` | typed, checked by `scene check`, a reference is a node index, no allocation; read it once at spawn (ENTITIES.md, Authored data) |
| a level as data you change without a rebuild | `[scenes.*]` in the manifest → `BakedScene::parse` | the bake runs on every platform; live reload on the PC |
| a level compiled into the game (no parser) | `cargo xtask scene export` → `&[SceneNode]` | `no_std` data, checked for drift by `scene_codegen` |
| a value that changes over a life or a level (a spark's size, a light's flicker, an ease) | a `Curve` of `CurveKey`s, authored as `*.curve.ron` and exported with `cargo xtask curve export` | keyframes with tangents, a step, and a wrap before and after; plain `f32` math, the same bits on every target |
| the balance: speeds, prices, odds, waves | a `[tuning.*]` table, read as constants or through `Live<T>` | typed RON, checked by line, `tuning diff` for the review; the PC changes it while the game runs |
| a color that changes over a life | a `Gradient` (color keys, alpha keys) | blended or stepped, `Color` bytes out; drives `ParticleSystem::draw_with` through a `ParticleLook` |
| a body that walks, jumps, climbs steps | `CharacterController<f32>` (or `<Fx>` for lockstep sims) | deterministic on every target; `move_aabb` with its options off |
| a ray, an overlap, a sweep | `StaticWorld` / `World` queries with a layer mask | grid queries equal to a scan, same bits everywhere |
| "did the player enter this zone" | `TriggerTracker` | Enter / Stay / Exit in a fixed order |
| a character's clips chosen by speed and state | an animation graph (`assets/anim/<name>.anim.ron`) and an `AnimGraphInstance` | the logic is data, checked by `anim check`, simulated headless |
| a character with 55 to 65 joints and four weights a vertex (a humanoid with fingers) | `skinning = "smooth4"` in its `[models.*]` entry, `platforms = ["pc", "web"]`, and a reduced model of at most 32 joints as the console's per-platform variant | up to 128 joints on the PC and the Web ([ADR 0055](adr/0055-skeleton-tier.md)); a console's bake of the big one fails naming the model, the limit and the variant key |
| 22 animated players on the N64 | `GraphTables` + `GraphInstance<L, I, E>`, or the layers read as data | an `AnimGraphInstance` update costs ~400 µs on the N64 |
| a big level that doesn't fit at boot | asset groups (`groups = [..]`) + `Platform::load_group` | loaded in time slices against each console tier's RAM |

### Platform and services

| I want… | Use | Because |
|---|---|---|
| to read data files at run time | `Platform::blob(BlobId::from_path(..))` (`[blobs.*]`) | the same bytes on every target |
| to save progress | `save::write_versioned` + `save_begin`/`save_step`, `load_game` at start | two slots survive a cut write; the N64 writes one EEPROM block a frame |
| more on the Expansion Pak or the New 3DS | data keys `n64_expanded` / `n3ds_new`, or `platform.hw_tier()` | one ROM or app for both tiers |
| a different path on a different machine | fields of `renderer.caps()` (`light_tier`, `shadow_tier`…) or `caps.base()` | never `caps == Caps::N64`: tiers and the PC's resolution differ |
| achievements | `assets/achievements.ron` + `Platform::unlock` / `set_stat` | Steam on the PC, the game's save on the consoles |
| two or more local players | `Platform::players()` | four seats; player 0 is the `input` every update gets |
| replays and online play | `Game::state_hash`, `save_state`, `load_state` | `TREC` replays and ggrs rollback use them |
| a touch target the same physical size on every screen | `density::picture_px(44.0, platform.display_density(), pixel_scale)` | density is 1 on the consoles, the window's scale or `devicePixelRatio` elsewhere |
| a Quit entry or a link to a form | show it only if `platform.can_quit()` / `can_open_url()`; `request_quit()`, `open_url("https://…")` in the update that sees the press | a browser opens a tab only for a click, key or tap; the consoles do nothing |
| a loading bar, a rotate prompt, an icon on the Web | the project's own page: `[web] template = "web/index.html"` | [the recipe](#give-the-web-build-its-own-page); without it, the engine's developer page |
| timings | `zone!("name")` and `cargo xtask trace` | compiled out unless `trino-core/trace` is on |

---

## Recipes

### Draw a sprite and text

castle64's HUD: a fixed `TextBuf` written with `write!` (no allocator), a sprite, then
the text. `text_factor()` follows the player's text-size setting.

<!-- snippet: examples/castle64/src/lib.rs#hud-text -->
```rust
// Counters as bitmap text (no allocator: fixed TextBuf + write!).
let text_k = self.access.clamped().text_factor();
let hud_scale = (2.0 * text_k).min(3.0);
let hud = TextParams {
    scale: hud_scale,
    ..TextParams::DEFAULT
};
let mut buf = TextBuf::<8>::new();
let _ = write!(buf, "x{:02}", self.total_coins().min(99));
renderer.draw_sprite(S_COIN, Vec2::new(6.0, 6.0), &SpriteParams::default());
renderer.draw_text(F_HUD, Vec2::new(26.0, 6.0), buf.as_str(), &hud);
```

Draw 2D after the frame's last 3D draw: it then draws at the output resolution, and a 2D
draw also flushes the current 3D batch. Handles such as `S_COIN` and `F_HUD` are
`SpriteId::from_path("sprites/coin")`-style constants: the FNV-1a hash of the logical
path, stable across reloads and platforms.

### Draw a model with `ModelParams`

`ModelParams` grows with the engine: build it with `ModelParams::tinted(c)` or
`ModelParams { .., ..ModelParams::DEFAULT }`, never as a bare literal. Solid Eleven's
helpers:

<!-- snippet: examples/solid-eleven/src/render/mod.rs#model-params -->
```rust
pub(crate) fn unlit(tint: Color) -> ModelParams {
    ModelParams {
        tint,
        shading: Shading::Unlit,
        ..ModelParams::DEFAULT
    }
}
```

castle64 draws its blocks with a per-draw tint (pulsing lava) and `gloss` where the
torches burn; `plain` is `ModelParams::default()`:

<!-- snippet: examples/castle64/src/lib.rs#draw-model -->
```rust
// Lava pulses through a per-draw tint (ModelParams).
let params = if b.kind == BlockKind::Lava {
    let glow = 190 + (65.0 * tri_wave(self.level_time * 0.6)) as u8;
    ModelParams::tinted(Color::rgb(255, glow, glow))
} else if !torches.is_empty() {
    // Polished stone where torches burn: their highlights on
    // the PC (per-vertex targets ignore gloss).
    ModelParams { gloss: 70, ..plain }
} else {
    plain
};
renderer.draw_model(
    block_model(b.kind),
    &Transform3 {
        position: center,
        rotation: Vec3::ZERO,
        scale: b.size,
    },
    Material::VertexLit,
    &params,
);
```

A tint, emissive or palette change is a draw parameter, not a new mesh: the N64's RSP
overlay takes tints and palettes (a palette costs an overlay switch, so draw recolored
crowds together).

### Camera and light every frame

The camera and the light are renderer state that outlives a frame (and a game): set both
every frame, or the game inherits whatever drew before. Stereo goes first, before the
first top-screen draw.

<!-- snippet: examples/castle64/src/lib.rs#camera-light -->
```rust
let camera = Camera3 {
    eye: target + dir * cam_dist,
    target,
    ..Camera3::default()
};
// Stereo before the first draw: the player on the screen's plane
// (the 3DS draws two eyes while its slider is up; elsewhere a no-op).
renderer.set_stereo(Some(&stereo_at(cam_dist)));
renderer.set_camera(&camera);
// Light is renderer state and outlives a frame: declare it every
// frame, or the game inherits whatever drew before (on consoles the
// self-test's showcase leaves its colored, fogged light behind).
let light = if l.torches.is_empty() {
    DEFAULT_LIGHT
} else {
    TORCH_ROOM_LIGHT
};
renderer.set_light(&light);
```

`set_local_lights`, `set_ambient_occlusion`, `set_shadows`, `set_post` and `set_water`
are cleared at `begin_frame`: declare them each frame before the draws they affect.

A camera can bank (`up`, or `Camera3::rolled`) and move its near plane (`near`, 0.025 to 1.0:
a farther plane gives a finer z-buffer, but on the N64 it keeps every draw off the RSP). To
put a HUD marker or a speech balloon on a world point, ask the camera where the point lands:

<!-- snippet: crates/core/tests/camera.rs#camera-roll-marker -->
```rust
// A camera banked 2 degrees along a curved track, its near plane at 0.3.
let camera = Camera3 {
    eye: Vec3::new(0.0, 1.5, -6.0),
    target: Vec3::new(0.0, 1.0, 0.0),
    near: 0.3,
    ..Camera3::DEFAULT
}
.rolled(2.0 * core::f32::consts::PI / 180.0);
// A marker over an enemy's head, on a picture `screen` pixels big: `None`
// when the point is behind the camera or off the picture, so the marker
// is simply not drawn there.
let screen = Vec2::new(320.0, 240.0);
let head = Vec3::new(1.0, 2.2, 3.0);
let marker = camera.world_to_screen_visible(head, screen);
```

### Play a sound and music

Sounds and music are `SoundId` / `MusicId` constants from logical paths
(`SoundId::from_path("sounds/jump")`); the bake turns the WAV master into each platform's
codec. castle64 starts its looped theme once:

<!-- snippet: examples/castle64/src/lib.rs#music -->
```rust
if !self.music_started {
    self.music_started = true;
    audio.play_music(MUSIC, true);
}
```

and plays a one-shot where it happens (see the [controller recipe](#move-a-character-with-the-controller)
for the jump). `play_sound_with` takes a `SoundParams` for positional voices, and
`set_bus_volume(Bus::Music, v)` sets a bus; audio calls never change the simulation, so
replays stay deterministic.

### Read input

`InputState` holds buttons, the stick (Y-up; the screen is Y-down), the keyboard as a
`KeySet` and an optional pointer. Fresh presses compare with the previous frame's state,
which the game keeps (`self.prev = *input` at the end of `update`).

<!-- snippet: examples/castle64/src/lib.rs#input-move -->
```rust
// Movement relative to the camera (the stick is Y-up).
let mut dir_in = input.stick;
if input.is_down(Button::DpadLeft) {
    dir_in.x = -1.0;
}
if input.is_down(Button::DpadRight) {
    dir_in.x = 1.0;
}
if input.is_down(Button::DpadUp) {
    dir_in.y = 1.0;
}
if input.is_down(Button::DpadDown) {
    dir_in.y = -1.0;
}
```

A touch on the 3DS (or the mouse on the PC's simulated touch screen) is on
`Screen::Bottom`, in that screen's pixels; ask for the screen you mean:

<!-- snippet: examples/castle64/src/lib.rs#touch-button -->
```rust
/// The pointer holds `button` on the bottom screen (a touch, or the mouse
/// on the PC's simulated touch screen). Top-screen clicks never count.
fn touching(input: &InputState, button: Rect) -> bool {
    input.pointer_down(PointerButton::Primary)
        && input
            .pointer_on(Screen::Bottom)
            .is_some_and(|p| button.contains(p))
}
```

### Several fingers

`input.touches()` is every finger on the touch screen: up to five on the PC and the Web,
one on the 3DS, none on the N64. Each has an `id` that never comes back, a `position` in
game pixels (outside the picture for a finger in the bars), a `screen` and a `phase`:
`Began`, `Moved`, `Stationary`, then `Ended` or `Cancelled` (the window lost focus, the
phone turned) for one last frame. A tap shorter than a frame still begins and ends.

`Began`, `Ended` and `Cancelled` last one frame: read the fingers once per frame, outside a
`FixedStep`'s step loop (a frame with no step would miss them, one with two would see them
twice). A game that clicks on release also checks `input.pointer_cancelled()`: a cancelled
finger or a lost focus lets go without a click, as the engine's UI does.

The oldest finger is also the pointer, so menus work untouched. A game that reads the
fingers checks `input.pointer_source()` and ignores a finger's pointer, or one tap counts
twice:

<!-- snippet: crates/core/tests/touch.rs#touch-controls -->
```rust
/// Two thumbs on a 320-pixel-wide picture: a finger that lands on the left
/// half is a stick around where it landed, one on the right half holds jump.
/// A mouse jumps with its button.
#[derive(Default)]
struct Thumbs {
    /// The stick's finger and where it landed.
    stick: Option<(u32, Vec2)>,
}

impl Thumbs {
    /// The stick (Y-up, each axis -1..=1) and whether jump is held.
    fn read(&mut self, input: &InputState) -> (Vec2, bool) {
        let mut stick = Vec2::ZERO;
        // A finger is also the pointer: don't count it twice.
        let mut jump = input.pointer_source() == PointerSource::Mouse
            && input.pointer_down(PointerButton::Primary);
        for t in input.touches() {
            if t.phase == TouchPhase::Began && t.position.x < 160.0 && self.stick.is_none() {
                self.stick = Some((t.id, t.position));
            }
            match self.stick {
                Some((id, from)) if id == t.id => {
                    if t.phase.is_down() {
                        let x = (t.position.x - from.x) / 32.0;
                        let y = (from.y - t.position.y) / 32.0;
                        stick = Vec2::new(x.clamp(-1.0, 1.0), y.clamp(-1.0, 1.0));
                    } else {
                        self.stick = None;
                    }
                }
                _ => jump |= t.phase.is_down() && t.position.x >= 160.0,
            }
        }
        (stick, jump)
    }
}
```

`platform.has_touch_screen()` says whether to draw the controls (the PC only knows after
the first finger) and `platform.is_mobile()` whether this is a phone or a tablet.

### Save progress

Saves are framed and versioned, and written a step per frame (one EEPROM block on the
N64). castle64 writes whenever its progress changed, unless the save on the medium came
from a newer version:

<!-- snippet: examples/castle64/src/lib.rs#save-write -->
```rust
let now = self.progress();
if !self.saves.blocked && self.saves.written != Some(now) {
    let table = AchievementTable::from_platform(platform).unwrap_or(self.ach_table);
    let state = platform.achievements();
    let mut data = [0u8; progress::MAX];
    let mut tagged = [0u8; progress::MAX];
    if let Some(n) = now.encode(&table, &state, &mut data)
        && let Some(k) =
            trino_core::save::write_versioned(progress::VERSION, &data[..n], &mut tagged)
        && platform.save_begin(&tagged[..k]).is_ok()
    {
        self.saves.written = Some(now);
    }
}
let _ = platform.save_step(2_000);
```

At start, `trino_core::save::load_game(self, platform, &mut buf, VERSION)` reads the
newest intact slot, calls `Game::migrate_save` for older versions and reports
`SaveStatus::RecoveredFromBackup` or `Corrupted`. Design saves for the N64's 2048 bytes
(`Caps::save_bytes`). Never enable saving in smoke, bot, replay or self-test runs.

### Load a scene at run time

A `[scenes.*]` entry bakes a scene to a `TSCN` blob; `BakedScene::parse` reads it on every
target. The showcase builds its game from the blob the same way it builds it from the
exported code (`from_scene` takes any iterator of `SceneNode`s and the scene's
`PropsSection`, the typed data authored on its entities):

<!-- snippet: examples/showcase/src/lib.rs#baked-scene -->
```rust
/// The level from the baked `TSCN` blob — the same scene loaded at
/// runtime (data-driven levels; no rebuild to change the layout).
pub fn from_baked(baked: &BakedScene, screen: Vec2) -> Self {
    let mut game = Self::from_scene(
        baked.nodes(),
        baked.props_section(),
        baked.camera(),
        baked.light(),
        baked.clear(),
        screen,
    );
    game.set_shadows(baked.shadows(), baked.receivers());
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    game.set_lights(baked.lights());
    game
}
```

The bytes come from `platform.blob(BAKED)` with `BAKED = BlobId::from_path(
"scenes/showcase")`. How the nodes become run-time entities (`EntityStore<N>`) is in
[ENTITIES.md](ENTITIES.md).

### Move a character with the controller

castle64's player body: a box, gravity and fall cap, with steps and snap-down on.

<!-- snippet: examples/castle64/src/lib.rs#controller-config -->
```rust
/// The player's body for the engine controller: castle64's box, gravity
/// and fall cap, 120 substeps a second, with the controller's options on
/// (issue #115): ledges up to [`STEP_HEIGHT`] are climbed while walking and
/// the body follows the ground down as far, so short box edges and the
/// movers' lips no longer stop a run or launch it.
fn player_body() -> ControllerConfig<f32> {
    ControllerConfig {
        step_height: STEP_HEIGHT,
        snap_down: STEP_HEIGHT,
        ..ControllerConfig::new(PLAYER_HALF.into(), GRAVITY, MAX_FALL)
    }
}
```

Jumping goes through the controller, so coyote time and jump buffering apply:

<!-- snippet: examples/castle64/src/lib.rs#controller-jump -->
```rust
self.load_body();
if self
    .body
    .jump(input.just_pressed(&self.prev, Button::A), JUMP_VELOCITY)
{
    self.vel = self.body.vel.into();
    self.on_ground = false;
    audio.play_sound(SND_JUMP);
}
```

Each frame the level's boxes become `Surface`s and the controller steps; the report says
whether it climbed, snapped, stands on the ground and on which solid (a moving platform
then carries the player):

<!-- snippet: examples/castle64/src/lib.rs#controller-step -->
```rust
let mut surfaces = [Surface::solid(Box3::new(V3::ZERO, V3::ZERO)); MAX_SOLIDS];
for i in 0..n_solids {
    surfaces[i] = Surface::solid(Box3::from_aabb(&boxes[i]));
}
self.load_body();
let rep = self.body.step(dt, &surfaces[..n_solids], &[]);
self.steps_climbed += rep.stepped as u32;
self.snaps += rep.snapped as u32;
self.pos = self.body.pos.into();
self.vel = self.body.vel.into();
self.on_ground = rep.on_ground;
self.standing_mover = rep.standing_on.and_then(|i| solids[i].mover);
```

`CharacterController<Fx>` runs the same code in Q16.16 for integer-deterministic sims;
`cargo xtask physics query <scene> --drop x,y,z` answers what a body would land on.

### Push a body out of what moved into it

The controller resolves a body against what it walks into; it does not look at what
moves *into* the body (a door that swings shut, a platform that rises, a crate a game
drops on it). `World::penetration` answers that: every solid the shape overlaps, with
the unit `normal` out of the solid and the `depth` to move along it (the shortest way, per
solid; a box turned about Y pushes along its own face). `push_out` turns the contacts into
one move: the shortest that clears all of them by a skin. A body in a corner or in an
acute groove (a ramp that runs down into a wall, two walls turned toward each other) has
a way out up the crease that pushing out of one face at a time only crawls toward, so
the loop asks the body grown by its skin (`CastShape::grown`, so a wall it merely rests
against counts) and moves by `push_out`. A body pinched between two solids that face
each other closer than it is wide has no way out, and each push moves it into the other,
so the loop stops after four rounds and `pinched` says so: the body is left on the last
push and the game decides (crush it, push it along the gap, or leave it).

<!-- snippet: crates/core/tests/physics_penetration.rs#push-out -->
```rust
let mut found = [Penetration {
    index: 0,
    normal: Vec3::ZERO,
    depth: 0.0,
}; 8];
// Ask with the body grown by its skin, so what it only touches (a wall it
// rests against) is part of the answer, and take the shortest move that
// clears all the contacts at once: a corner or a groove has a way out
// that pushing out of one face at a time only crawls toward.
let skinned = shape.grown(0.001);
for _ in 0..4 {
    let n = world.penetration(skinned, at, LAYER_ALL, &mut found);
    if n == 0 {
        break;
    }
    at += push_out(&found[..n.min(found.len())], 0.0001);
}
// Still inside something after four rounds: a body pinched between two
// solids that face each other closer than it is wide has nowhere to go,
// each push moves it into the other. `at` is the last push; crush the
// body, or leave it.
let pinched = world.penetration(shape, at, LAYER_ALL, &mut []) > 0;
```

A move of exactly `depth` only touches, hence the skin. A one-way box never pushes.
Against a mesh use `penetration_meshes` (one contact per mesh: the deepest triangle the
body is in front of, so a thin closed slab pushes the body out of the face it came
from; a body behind every triangle, under a one-sided floor or inside a closed mesh,
takes the shallowest, the nearest way out); its `Penetration`s go to `push_out` like the
solids'. `cargo xtask physics query <scene> --penetration capsule:0.3,1.2 x,y,z` prints
the contacts and the deepest from the shell.

### Move a body with casts

A character mover built on `shape_cast` moves a body along a path, stops where it meets
something and slides along it. A cast answers in terms of contact at an exact `t`, and a
body that moves to exactly `t` is sitting on the surface, within the rounding of the
float it was computed with: about three cast landings in ten end a rounding error
*inside* the surface (measured over random landings on floors, turned boxes, ramps and
mesh floors), and a cast that starts inside a solid is blocked in every direction, even
straight up. So:

- **Stop a skin short of `t`** (a millimetre is enough; the engine's `sqrt` is
  approximate, so the contact on a mesh or a ramp is only exact to a few millionths of
  its size), and move from there.
- **Resolve `inside` before casting**: a hit with `inside` set means the body already
  overlaps the solid, and `hit.normal` is the way out (the same direction `penetration`
  takes, for a box too). Run the push-out loop above, then cast again.
- A direction component under 1e-6 is parallel to a face: a body moving along a floor
  with a hair of downward drift is free, and ends up to 1e-6 of the move inside, which
  the next skin absorbs.
- Resting exactly on a face is not a hit when the body slides along it or leaves it; it
  is `t = 0` with the face's normal when it moves into it.

<!-- snippet: crates/core/tests/physics_contact.rs#move-cast -->
```rust
let dir = (to - from).normalized();
match world.shape_cast(shape, from, to, LAYER_ALL) {
    // Inside already (pushed, or landed a rounding error deep): resolve
    // it first, then cast again. Never move from here.
    Some(hit) if hit.inside => from,
    // Stop a skin short of what it hits. A body that stops exactly on `t`
    // can end a rounding error inside, and the next cast from there is
    // blocked in every direction.
    Some(hit) => from + dir * (hit.t - 0.001).max(0.0),
    None => to,
}
```

From where the body stopped, slide along the surface it hit (project the rest of the
move onto the plane of `hit.normal`) and cast again.

### Play an animation graph

The showcase robots play `assets/anim/robot.anim.ron` (baked to the `anim/robot` blob and
read through a `GraphBlob`). An instance starts in the state named like the robot's clip,
with a boolean parameter set:

<!-- snippet: examples/showcase/src/lib.rs#graph-start -->
```rust
let mut inst = AnimGraphInstance::new_in(graph, state);
if let Some(m) = moving {
    inst.set_bool(m, Some(id) == self.walker);
}
self.robots[n] = Some((id, inst));
```

It advances with the game's own clock:

<!-- snippet: examples/showcase/src/lib.rs#graph-update -->
```rust
// The robots' graph clocks take the same steps as `time`.
if let Some(g) = self.robot_graph.graph() {
    let step = if self.look.paused { 0.0 } else { dt };
    for (_, inst) in self.robots.iter_mut().flatten() {
        inst.update(&g, step);
    }
}
```

and its pose is an `AnimRef` that goes into `ModelParams::anim`, which every backend
draws with no animation code of its own:

<!-- snippet: examples/showcase/src/lib.rs#graph-pose -->
```rust
let graph = self.robot_graph.graph();
let robot = self
    .robots
    .iter()
    .flatten()
    .find(|(r, _)| *r == id)
    .zip(graph)
    .map(|((_, inst), g)| inst.anim(&g));
```

For crowds on the N64 use `GraphTables` and a sized `GraphInstance<L, I, E>` instead
(ADR 0040).

### Drive a UI screen from code

The project template's menus. `ScreenBlob::new("title")` names the baked `ui/title`
screen; `blob.get(platform)` in `update_with` fetches it (and follows live edits on the
PC). In `update`, `Ui::update` moves the focus and reports events:

<!-- snippet: templates/new-game/src/lib.rs#ui-screen-update -->
```rust
let mut next = None;
for e in self.ui.update(screen, input, &self.prev, dt).iter() {
    let to = match e {
        UiEvent::Click { action, .. } => {
            audio.play_sound(BEEP);
            self.ask = self.ask.or(ask_for(action));
            self.change_access(action, 0);
            self.action(action)
        }
        UiEvent::Changed { bind, value, .. } => {
            self.change_access(bind, value);
            let bus = match bind {
                "music" => Some(Bus::Music),
                "sfx" => Some(Bus::Sfx),
                _ => None,
            };
            if let Some(bus) = bus {
                audio.set_bus_volume(bus, value as f32 / 10.0);
            }
            audio.play_sound(BEEP);
            None
        }
        UiEvent::Back { action } => {
            // Backing out of the crash question answers "no".
            if self.mode == Mode::CrashAsk {
                self.ask = self.ask.or(ask_for(action));
            }
            self.action(action)
        }
        UiEvent::Moved { .. } => None,
    };
    next = next.or(to);
}
if let Some(mode) = next {
    self.go(mode);
}
```

In `render`, `UiEnv` carries the renderer's target, the interface scale, the player's
accessibility settings and the string table:

<!-- snippet: templates/new-game/src/lib.rs#ui-screen-draw -->
```rust
if let Some(screen) = blob.and_then(ScreenBlob::screen) {
    let env = UiEnv::of(renderer)
        .with_interface_scale(self.interface_scale)
        .with_access(&self.settings);
    match self.strings.table() {
        Some(t) => self.ui.draw(renderer, screen, &env.with_strings(t)),
        None => self.ui.draw(renderer, screen, &env),
    }
}
```

Draw screens after the world's 3D (a `Model3d` node sets its own camera).

### Translate with `Localizer`

At run time a game calls `loc.load(platform)` (the baked `i18n/<lang>` tables) and picks
the language: the saved choice, then the system's (`Platform::system_language()`), then
the default. The core's tests show the rule:

<!-- snippet: crates/core/tests/i18n.rs#localizer-pick -->
```rust
let sys = LangTag::parse("pt_BR.UTF-8");
assert_eq!(sys.unwrap().as_str(), "pt-BR");
assert_eq!(l.pick(None, sys), LangId::new("pt-BR"));
assert_eq!(
    l.pick(Some(LangId::new("es-ES")), sys),
    LangId::new("es-ES")
);
// A saved language the build no longer has: the system's.
assert_eq!(
    l.pick(Some(LangId::new("de-DE")), sys),
    LangId::new("pt-BR")
);
// The 3DS reports a bare language.
assert_eq!(l.pick(None, LangTag::parse("es")), LangId::new("es-ES"));
// Nothing fits: the default (first) table.
assert_eq!(l.pick(None, LangTag::parse("ja")), LangId::new("en-US"));
```

Plurals and numbers follow each language's CLDR rules and locale, written into a
`TextBuf` with integers only, so every target prints the same digits:

<!-- snippet: crates/core/tests/i18n.rs#localizer-plural -->
```rust
let n = |v| [Arg::int("n", v)];
assert_eq!(l.tr_fmt(GUESTS, &n(1), &mut buf), "1 guest");
assert_eq!(l.tr_fmt(GUESTS, &n(0), &mut buf), "0 guests");
assert_eq!(l.tr_fmt(GUESTS, &n(1200), &mut buf), "1,200 guests");
l.set_language(LangId::new("pt-BR"));
// CLDR pt: one is i = 0..1.
assert_eq!(l.tr_fmt(GUESTS, &n(0), &mut buf), "0 convidado");
assert_eq!(l.tr_fmt(GUESTS, &n(1), &mut buf), "1 convidado");
assert_eq!(l.tr_fmt(GUESTS, &n(2), &mut buf), "2 convidados");
```

`tr(key)` returns the text through the fallback chain; `UiStrings` lets a `Localizer`
drive UI screens directly.

### Behave differently per platform

Ask the renderer's `Caps` for the property you depend on, never which console it is.
castle64 draws its torch posts unlit where lights are per vertex (on the N64 a lit post
would leave the RSP for the CPU T&L, ~1.7 ms each):

<!-- snippet: examples/castle64/src/lib.rs#caps-tier -->
```rust
let per_vertex = renderer.caps().light_tier == LightTier::PerVertex;
let post = if per_vertex {
    ModelParams {
        tint: Color::rgb(70, 66, 74),
        shading: Shading::Unlit,
        ..plain
    }
} else {
    plain
};
```

Never compare a whole table (`caps == Caps::N64`): a hardware tier's table differs
(`Caps::N64_EXPANDED`) and the PC's console profiles carry their own picture size.
When you must know the console, compare `caps.base()` with its table, or read
`caps.family`. For more content on the bigger tiers, prefer data (`n64_expanded` /
`n3ds_new` keys in scenes, LOD starts, particle caps) over code; `Platform::hw_tier()` is
there for the rest. The per-platform numbers are in
[ARCHITECTURE.md › One API, four platforms](ARCHITECTURE.md#one-api-four-platforms).

### Run a simulation at a fixed step

Unity runs physics in `FixedUpdate` at 0.02 s and the level design measures jump
distances in that step; `Game::update` runs once a frame with the measured `dt`. A
`FixedStep` is the accumulator between the two: it says how many steps this frame owes
and how far into the next one it is (`Steps::alpha`), so the renderer can draw between
the last two states. Time is counted in whole microseconds, so the counts are the same
on every target and in a recording, and a long frame is capped (`DEFAULT_MAX_STEPS`, 5)
instead of paying itself back with an ever longer one; `Steps::dropped` says what was
thrown away. A pause is a `dt` of 0.

<!-- snippet: crates/core/tests/sim_helpers.rs#cookbook-fixed-step -->
```rust
/// The body the simulation moves. It keeps where it was a step ago, so the
/// renderer can draw it between the two.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Ball {
    prev_y: f32,
    y: f32,
    vy: f32,
}

struct Sim {
    ball: Ball,
    clock: FixedStep,
    alpha: f32,
}

impl Sim {
    fn new() -> Sim {
        let ball = Ball {
            prev_y: 0.0,
            y: 0.0,
            vy: 6.0,
        };
        // Unity's default FixedUpdate: 50 steps a second, at most 5 a frame.
        Sim {
            ball,
            clock: FixedStep::new(50),
            alpha: 0.0,
        }
    }

    /// `Game::update`: once a frame, with the measured `dt`.
    fn update(&mut self, dt: f32) {
        let steps = self.clock.advance(dt);
        for _ in 0..steps.count {
            self.step(self.clock.step_dt());
        }
        self.alpha = steps.alpha;
    }

    /// The simulation: runs at the fixed step only, never per frame.
    fn step(&mut self, dt: f32) {
        let b = &mut self.ball;
        b.prev_y = b.y;
        b.vy -= 9.81 * dt;
        b.y += b.vy * dt;
        if b.y < 0.0 {
            b.y = 0.0;
            b.vy = 6.0;
        }
    }

    /// `Game::render`: read the state, change nothing. Between the step
    /// before the last and the last one, by the leftover fraction.
    fn draw_y(&self) -> f32 {
        self.ball.prev_y + (self.ball.y - self.ball.prev_y) * self.alpha
    }
}
```

The test beside it runs the same `Sim` at 30, 60, 144 and 77 frames a second and checks
that it ends exactly where that many hand-run steps put it. The price of interpolating is
that the picture shows the world up to one step in the past. Drop `alpha` (draw the
latest step) for something that must be exact, like a hit flash. After a scene load or a
menu, call `FixedStep::reset` so the time spent there is not owed.

The PC and the Web cut a frame to 0.1 s before the game sees it, so under 10 frames a second
the simulation runs slow whatever `with_max_steps` says. To let `FixedStep`'s cap decide,
raise the host's limit to match it: `config.max_dt = 1.0 / 3.0` for 16 steps at 50 Hz
(`RunConfig` in `pc/src/main.rs`, `WebConfig` in `web/src/lib.rs`).

### Timers and sequences as data: what a coroutine becomes

A coroutine is a cursor and a pile of captured locals the runtime hides. Written as data,
the cursor and the locals are fields, so a snapshot, a state hash and a replay take them
like any other. A one-shot timer (`Invoke`, a single `WaitForSeconds`) is one float:

<!-- snippet: crates/core/tests/sim_helpers.rs#cookbook-timer -->
```rust
/// A one-shot timer: what `Invoke("Reload", 2f)` or a `WaitForSeconds` is.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Timer {
    left: f32,
}

impl Timer {
    /// `true` on the one tick that crosses zero, `false` before and after.
    fn tick(&mut self, dt: f32) -> bool {
        if self.left <= 0.0 {
            return false;
        }
        self.left -= dt;
        self.left <= 0.0
    }
}
```

A routine with several waits is a table of `(duration, beat)` rows and a cursor. Call
`tick` from the fixed step, with the step's `dt`. A tick that spans several rows starts
each of them once, in order, and the overshoot carries over, so a slow frame does not
stretch the next beat:

<!-- snippet: crates/core/tests/sim_helpers.rs#cookbook-sequence -->
```rust
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Beat {
    Warn,
    Strike,
    Rest,
}

/// What a coroutine's `yield return new WaitForSeconds(..)` lines become: a
/// table of how long each beat lasts. It is data, so it can sit in a RON file.
const ATTACK: [(f32, Beat); 3] = [(0.5, Beat::Warn), (0.25, Beat::Strike), (1.0, Beat::Rest)];

/// Where the coroutine is: plain numbers, so a snapshot, a state hash and a
/// replay take it like any other field.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Sequence {
    index: usize,
    elapsed: f32,
    entered: bool,
}

impl Sequence {
    const START: Sequence = Sequence {
        index: 0,
        elapsed: 0.0,
        entered: false,
    };

    /// Advance by `dt`; `on_start` gets each beat as it begins, in order, even
    /// when one tick spans several. `true` once the table is done.
    fn tick(&mut self, rows: &[(f32, Beat)], dt: f32, mut on_start: impl FnMut(Beat)) -> bool {
        self.elapsed += dt;
        while let Some(&(secs, beat)) = rows.get(self.index) {
            if !self.entered {
                self.entered = true;
                on_start(beat);
            }
            if self.elapsed < secs {
                return false;
            }
            // Keep the overshoot: a long tick does not stretch the next beat.
            self.elapsed -= secs;
            self.index += 1;
            self.entered = false;
        }
        true
    }
}
```

What a table cannot say is a wait for a condition (`yield return new WaitUntil(..)`):
make that a beat whose row says "until" and test the condition in the beat's own code.
A long scripted scene that nothing else depends on is the case for the other way in
[MIGRATING.md](unity/MIGRATING.md#45-coroutines).

### A checkpoint is a copy of plain state

When everything the next step depends on is one `Copy` struct, a checkpoint is `let saved
= world` and a respawn is `world = saved`. That includes the simulation's random
generator: restored with the world, it rolls the same numbers again, so the second time
through a section is the same section. The rule for the generators is the point of the
recipe:

- the **simulation's** `Rng` is a field of the state, advances only inside the fixed step,
  and is hashed (`Rng::hash_into`) in `Game::state_hash`;
- a **cosmetic** `Rng` (sparks, shake, which idle plays) is another one, outside the state
  and the hash, so restoring a checkpoint does not rewind it and drawing one more spark
  cannot change what the simulation rolls.

<!-- snippet: crates/core/tests/sim_helpers.rs#cookbook-checkpoint -->
```rust
/// Everything the next step depends on, and nothing else: plain `Copy`
/// data, the simulation's `Rng` and the sequence's cursor included.
#[derive(Clone, Copy, PartialEq, Debug)]
struct World {
    pos: Vec2,
    coins: u32,
    rng: Rng,
    attack: Sequence,
}

struct Run {
    world: World,
    checkpoint: World,
    /// Cosmetic randomness: its own generator, outside the world, so
    /// restoring a checkpoint does not rewind it and drawing more sparks
    /// never changes what the simulation rolls.
    sparks: Rng,
}

impl Run {
    fn new(seed: u64) -> Run {
        let world = World {
            pos: Vec2::ZERO,
            coins: 0,
            rng: Rng::new(seed),
            attack: Sequence::START,
        };
        Run {
            world,
            checkpoint: world,
            sparks: Rng::new(0xc0ffee),
        }
    }

    /// One fixed step: the only place the world's generator is used.
    fn step(&mut self, dt: f32) {
        let w = &mut self.world;
        w.pos.x += 2.0 * dt;
        if w.rng.chance(0.1) {
            w.coins += 1 + w.rng.below(3);
        }
        w.attack.tick(&ATTACK, dt, |_| {});
    }

    /// Touching a checkpoint is a copy.
    fn reach_checkpoint(&mut self) {
        self.checkpoint = self.world;
    }

    /// Dying is a copy back. What is not in `World` (the sparks) keeps going.
    fn respawn(&mut self) {
        self.world = self.checkpoint;
    }

    /// What `Game::state_hash` adds for this run: the world's fields by hand
    /// (floats by their bits), the generator through `hash_into`.
    fn hash(&self) -> u64 {
        let w = &self.world;
        let mut h = StateHasher::new();
        h.vec2(w.pos).u32(w.coins);
        w.rng.hash_into(&mut h);
        h.usize(w.attack.index).f32(w.attack.elapsed);
        h.bool(w.attack.entered);
        h.value()
    }
}
```

The test restores a checkpoint after 100 steps (with sparks drawn between them) and
checks the world and its hash are what they were at the checkpoint, then that the same
100 steps reach the same world. A checkpoint that must survive quitting goes through
the save API ([Save progress](#save-progress)): write the same fields, and the
generator's `state()` is one `u64`. A snapshot of a whole game is `Game::save_state`
(`TREC` v2 and crash tails use it). Keep the `FixedStep` out of the world and call
`reset` after a restore, so a respawn does not inherit half a step.

### Shape a value over time with a curve and a gradient

A spark that swells, settles and fades is two pieces of data, read at the fraction of its
life lived. The size is a `Curve`: keyframes (`CurveKey`: time, value, the slope arriving
and the slope leaving) joined by cubic Hermite segments, with `Clamp`, `Loop` or `PingPong`
before the first key and after the last. An infinite slope makes a segment a step. You
write it as text, so an artist or an agent can tune it without touching Rust:

<!-- curve-file: examples/castle64/curves/selftest.curve.ron -->
```ron
// A size over a spark's life, authored as text (issue #183): it swells,
// settles into a plateau, steps up at the end and plays back and forth after
// its last key. `cargo xtask curve export` writes it as examples/castle64/src/
// curves_gen.rs.
(
    version: 1,
    post: PingPong,
    keys: [
        (time: 0.0, value: 0.0),
        (time: 0.25, value: 1.0, out: Linear),
        (time: 0.6, value: 0.4),
        (time: 0.8, value: 0.4, out: Step),
        (time: 1.0, value: 1.5, in: Slope(2.0), out: Flat),
    ],
)
```

Each key's `in` and `out` is `Auto` (the default: the slope through its neighbours, flat
at the ends), `Flat`, `Linear` (the straight line to the neighbour), `Slope(s)` or `Step`.
`cargo xtask curve check <file>` parses and validates the file; `cargo xtask curve export
<file> <out.rs>` writes `no_std` Rust (`SELFTEST_KEYS` and `SELFTEST`, both `const`) with
every tangent resolved, so no console parses anything. The `curve_cli` test fails when the
generated file or this page drifts from the source. The colors are a `Gradient`, with
their own keys for the alpha; `ParticleLook` hands both to the particle system:

<!-- snippet: examples/castle64/src/selftest.rs#cookbook-curve-look -->
```rust
/// A spark's tint over its life, as data: the colors and the alphas have
/// their own keys.
const SPARK_COLORS: [ColorKey; 3] = [
    ColorKey::new(0.0, Color::rgb(255, 60, 0)),
    ColorKey::new(0.3, Color::rgb(250, 220, 40)),
    ColorKey::new(1.0, Color::rgb(30, 30, 90)),
];
const SPARK_ALPHAS: [AlphaKey; 3] = [
    AlphaKey::new(0.0, 0),
    AlphaKey::new(0.6, 255),
    AlphaKey::new(1.0, 40),
];

/// The size is the curve `cargo xtask curve export` wrote from
/// `curves/selftest.curve.ron`; both are read at the fraction of the life
/// lived. Draw with `sparks.draw_with(renderer, &SPARK_LOOK)`.
const SPARK_LOOK: ParticleLook<'static> = ParticleLook {
    size: Some(crate::curves_gen::SELFTEST),
    color: Some(Gradient::new(
        &SPARK_COLORS,
        &SPARK_ALPHAS,
        GradientMode::Blend,
    )),
};
```

`Curve::evaluate(t)` and `Gradient::evaluate(t)` never panic: no keys give 0 and opaque
white, a NaN time reads the first key, and `Curve::validate` says what is wrong with keys
you wrote by hand (the RON path runs it for you). A `ParticleLook` with `None` for a side
leaves that side to the emitter's linear `size` and `color` ranges, so an effect baked
before curves existed draws as it did. Rotations come with the same promise: see
[Quaternion and scalar helpers](unity/MIGRATING.md) for the Unity names.

### Tune the balance of a running game

Speeds, prices and odds go in a `[tuning.*]` table
([ASSETS.md](ASSETS.md#tuning-tables)): a RON file that `cargo xtask tuning export` writes as
constants. The platformer includes them and keeps a `Live` copy in its state:

<!-- snippet: examples/platformer/src/lib.rs#cookbook-tuning-include -->
```rust
/// The balance (`assets/shared/tuning/platformer.tuning.ron`): constants, and
/// on the PC a table that follows the file while the game runs (ADR 0087).
pub mod tuning {
    include!("tuning_gen.rs");
}
```

<!-- snippet: examples/platformer/src/lib.rs#cookbook-tuning-refresh -->
```rust
self.tuning.refresh(platform);
self.update(input, audio, dt);
```

`self.tuning.hero.speed` is then the file's value. With `live = true` in the manifest, run the
game on the PC as you always do in development and save the RON file: the next frame uses it, and no
compiler runs. On the N64, the 3DS and the Web `Live` is empty and the same expression is the
constant. For a value nobody tunes live, read `tuning::Platformer::BAKED.hero.speed`.

### Draw a trail, a line or a rope

A sword swipe, a comet's tail, a grappling rope and a laser are all a list of points in
space drawn as a strip of quads: a width that changes along it, a color that fades, the
flat side turned to the camera. `RibbonWriter` writes that strip into vertex and index
slices you own (no allocation, so nothing is reclaimed per frame) and hands back the
`DynamicMesh` for `draw_mesh`. The look is data, like a particle's: a `Curve` for the width
and a `Gradient` for the color, both read from 0 at the first point to 1 at the last.

<!-- snippet: examples/castle64/src/selftest.rs#cookbook-ribbon-look -->
```rust
// A trail's look: the width falls along it (full at the head, a thread
// at the tail), the color goes through a gradient, and the flat side
// turns to the camera.
let mut style = RibbonStyle::new(Alignment::view(&camera));
style.width = Curve::new(&RIBBON_WIDTH_KEYS, Wrap::Clamp, Wrap::Clamp);
style.width_scale = 0.4;
style.color = Gradient::new(&SPARK_COLORS, &SPARK_ALPHAS, GradientMode::Blend);
style.cap_vertices = 3;
```

`Alignment::View { eye }` turns each segment to a camera at `eye`, `ViewDirection` takes one
direction for an orthographic or 2.5D camera, and `Local { normal }` lays the ribbon flat in
a plane. `corner_vertices` and `cap_vertices` round the corners and the ends (0 mitres the
corners and leaves the ends flat), and `UvMode::Tile(len)` repeats a texture every `len`
units (`DynamicMesh::textured` binds it). A `Trail` follows one moving point: call `update`
once a frame, and the writer turns it into a ribbon:

<!-- snippet: examples/castle64/src/selftest.rs#cookbook-ribbon-trail -->
```rust
// The trail follows a point: it keeps a position every 0.1 units, for
// 0.6 seconds each.
let mut trail = Trail::<32>::new(TrailConfig {
    lifetime: 0.6,
    min_vertex_distance: 0.1,
    emitting: true,
    along: Along::Age,
});
for frame in 0..40 {
    trail.update(1.0 / 60.0, comet(frame));
}
// Write it into the game's buffers, within what the target draws;
// `draw_mesh` takes what the writer wrote.
let mut writer = RibbonWriter::new(&mut vertices, &mut indices).with_max_vertices(max_vertices);
writer.strand(&trail, &style).map_err(refused)?;
```

`set_emitting(false)` lets the trail run out, `clear()` empties it (call it when the point
teleports, or the trail draws a line across the jump), and `Along::Length` reads the curve
and gradient along the trail's length instead of its age. A rope is the same call over a
`Rope`, whose points a Verlet step moves between pinned ends:

<!-- snippet: examples/castle64/src/selftest.rs#cookbook-ribbon-rope -->
```rust
// A rope of twelve points and eleven segments, 3 units long, pinned to an
// anchor and to a hook the game moves; gravity does the rest.
let anchor = Vec3::new(0.0, 2.0, 0.0);
let mut rope = Rope::<12>::new(anchor, hook_at(0), 3.0, RopeConfig::DEFAULT);
for frame in 0..60 {
    let gravity = Vec3::new(0.0, -9.8, 0.0);
    rope.step(1.0 / 60.0, gravity, Some(anchor), Some(hook_at(frame)));
}
// Several strands share one writer, so they share one `draw_mesh`.
writer.strand(&rope, &style).map_err(refused)?;
```

Every strand is checked at its worst case first (`RibbonStyle::max_counts(points)` tells you
how big the buffers must be) and refused whole when it doesn't fit, or when the target draws
no dynamic meshes: `with_max_vertices(caps.max_dynamic_vertices)` makes the writer say so
on the consoles, where a game draws billboards along the trail's points instead. Draw with
`renderer.draw_mesh(&writer.mesh(), &Mat34::IDENTITY, &params)`, positions in world space
and the eye too; a translucent gradient wants `Shading::Unlit`, and `double_sided: true` if
the ribbon can be seen from behind (a `Local` one can). Step a rope from the
[fixed step](#run-a-simulation-at-a-fixed-step) for the same bits at any frame rate. See
[ADR 0058](adr/0058-ribbons.md).

### Give the Web build its own page

`cargo xtask build web` writes the engine's page: a "Loading…", a toolbar and a log for
whoever develops the game. A game for players brings its own
([ADR 0071](adr/0071-web-as-a-product.md)):

```toml
[web]
template = "web/index.html"  # the page
files = "web/files"          # optional: a folder copied beside it (icons, pictures)
```

A new project already has one, `web/index.html`. An older one copies it from
`templates/standalone/web/index.html`. Both paths stay inside the project: a link that
leads out of it stops the build. Names that start with a dot (`.env`, `.git`) are never
copied from `files`; the build prints each one it left out.

**What the build fills in:**

| Marker | Value |
|---|---|
| `{{TITLE}}` (required) | `[web] page_title`, else `[project] title` |
| `{{CANVAS_ID}}` (required) | `[web] canvas_id`, `trino-canvas` by default; another one also goes in `WebConfig::canvas_id` in the `web` crate |
| `{{DESCRIPTION}}` | `[project] description` |
| `{{WASM_BYTES}}`, `{{PACK_BYTES}}` | the sizes of `trino.wasm` and `assets/trino.pak` |

A required marker that is missing, or one that doesn't exist, stops the build with its
name. The title and the description are escaped for text and for attributes, not for
scripts: a script reads `document.title`.

**What the page is told.** `window` gets a `trino-loading` event, and
`__trino.loading` keeps the last one:

```js
window.addEventListener("trino-loading", ({ detail }) => {
  // detail = { phase, loaded, total, error, cause }
});
```

| `phase` | Meaning |
|---|---|
| `download` | `loaded` bytes of the asset pack, of `total`; `total` is `null` while the server gives no usable size (none, or that of a compressed answer). The last one always has `loaded === total` |
| `prepare` | the pack is here; textures and sounds are going up. The page can't animate now |
| `ready` | the game drew its first frame: hide the loading screen |
| `failed` | `error` says why; also a crash later on |

`cause` names a failure the player can do something about, for the page to say in their
language (the starter page does): `"memory"`, the GPU has no room for the smallest
picture; `"context-lost"`, the browser took the GPU away and did not give it back. Else
it is `null`, and `error` is for a report, not for the player.

Those are the pack's bytes. `trino.wasm` comes before it and is often the bigger one:
the starter page counts it itself, and uses the two size markers so its bar has a real
total on any server.

**A page on a phone with little memory** ([ADR 0091](adr/0091-web-memory.md)). The engine draws
smaller when the GPU has no room and starts over after a lost context, by itself. What is
left to choose:

- A door that opens on many models never seen before makes one long frame: their vertices go
  up with their first draw. Call `trino_core::preload_model(r, model)` for them behind the
  loading screen (it does nothing on the other targets), or set
  `WebConfig::mesh_upload_budget = Some(bytes)`: a model past it is not drawn until a later
  frame has room.
- `WebConfig::release_meshes = true` (`?release_meshes=1`) drops the page's copy of a model the
  GPU holds. A shadow or an `inspect_model` that starts later goes without for a moment, while
  the file is read again.
- After a refusal the picture stays small. A host of its own that leaves a big level calls
  `WebHost::retry_full_size()`.
- `WebConfig::keep_bundles = true` keeps each group's file in memory, for a page that must load a
  level again without a network.
- `WebConfig::idle_targets = Some(600)` lets a render target go after that many frames unused. Only
  for a game that draws each target in the frames that show it.
- After a lost context a render target is empty until it is drawn again. A page with a picture drawn
  once (a portrait, a map) draws it again now and then, or each time its screen opens.
- `__trino.info.vram` (the `TRINO_VRAM` line) says what is held, by kind, and the peak;
  `mesh_burst` is the longest frame of first draws.

**What a phone needs**, all in the starter page:

- **Sideways.** `screen.orientation.lock("landscape")` works only in fullscreen, and not
  in Safari. Ask for it after `requestFullscreen()`, expect a refusal, and show a "turn
  your device" message by `matchMedia("(orientation: portrait) and (pointer: coarse)")`.
  Sending `blur` to the window while the message covers the game makes
  `Platform::focused()` false, so the game can pause. Send it again on `ready` (before it
  the engine isn't listening) and whenever the focus or the tab comes back under the
  message (`covered()` in the starter page).
- **Fullscreen** needs a tap. Take the whole page (`document.documentElement`), not the
  canvas: only what is inside the fullscreen element is drawn, so the messages would be
  gone. `Platform::set_display` takes the canvas alone.
- **The notch.** `viewport-fit=cover` lets the canvas run under it. The game's UI keeps
  clear by itself (`Renderer::safe_area`); the page's own buttons use
  `env(safe-area-inset-*)`.
- **No zoom, scroll or long-press menu:** `touch-action: none`, `overscroll-behavior:
  none`, `-webkit-touch-callout: none`, `user-select: none`, and `gesturestart`
  prevented (Safari ignores `user-scalable=no`). The engine already stops the canvas's
  own context menu.
- **Sharpness.** Size the canvas with CSS only. The engine sets its `width` and `height`
  from the element's size and `devicePixelRatio`, and follows every change.
- **Languages.** The page's few texts are its own (`navigator.language`, or the `?lang=`
  the game reads); the game's come from its string tables.
- **Nothing from another site**: no fonts, no scripts. They delay the page, and a page
  under `Cross-Origin-Embedder-Policy` may not load them at all.

`cargo xtask test web` on a project with a page checks it in each browser: the bytes only
grow and end complete, also behind a server that compresses the pack; `__trino.loading`
says `ready` on a running game and `failed`, with the reason, when the pack is missing;
nothing of the developer page is left. How your page shows that is yours. Where it keeps
the starter's elements, they are checked too: `#loading` shows during the download and is
gone after, `#failed` shows a failure (another text once the game was running), `#rotate`
keeps the focus from the game.

### Open fast on a phone's browser

A browser compiles a render pipeline in one process, one after another, and the picture
waits behind them. On a phone one can take about 80 ms (measured on a recent high-end
Android phone, in Chromium 159's WebView), and it is the same on the next launch: no
cache survives there. A desktop browser hides this.

The engine builds a pipeline at its first use, and warms the rest up after the first
frame, one each time the browser is through the last
([ADR 0113](adr/0113-pipelines-at-first-use.md)). What is left to a game is what it asks
for:

- Keep `WebConfig::precompile` at `CURRENT`, its default: what the settings then on draw
  with. `EVERYTHING` adds every preset, MSAA on and off and every color-vision view,
  hundreds of pipelines that a phone at Low never draws with, each of them a frame that
  takes its time.
- A game that draws under `set_linear_light` or in a 32-bit scene says so in the request
  (`CURRENT.with_linear(..)`, `.with_precision(ScenePrecision::Bits32)`), or the first frame
  that draws one compiles what it binds, and the rest of those families comes in the
  background.
- The request follows the settings: once a frame draws with something new (the post stack,
  MSAA, a linear blend), the rest of it is warmed without asking. A menu that changes a preset
  asks again with `Renderer::precompile` only to show a loading bar for it.
- A loading bar reads `Renderer::precompile_status` once a frame: `done` counts what the
  browser has compiled. It moves only between the browser's tasks, so a loop that waits for
  it inside one frame never ends, whether or not it draws.
- A `Blocking` request hands the browser everything at once and can't wait for it: don't
  make one there.

### Compare a frame with a committed picture

A game's own test runs it with no window, draws a frame and compares it with a PNG in the
project. A new project has one: `pc/tests/golden.rs` holds its pause menu to
`tests/golden/pc/pause.png`. For an older project, two pieces:

```toml
# pc/Cargo.toml: only the tests carry it, never the game's build
[dev-dependencies]
trino-runner-pc = { workspace = true, features = ["golden"] }
```

```toml
# trino.toml: `cargo trino test pc` fails when no test compares one of these
[test]
pc_goldens = ["pause"]
```

`trino_runner_pc::golden::headless_or_skip(config, make)` starts the run (`None` on a machine
without a GPU, a failure with `TRINO_REQUIRE_GPU=1`). Then play to the frame and compare:

<!-- snippet: templates/blank/pc/tests/golden.rs#game-golden -->
```rust
// A on the title's Play, Start in the game: each held for a frame.
for button in [None, Some(Button::A), None, Some(Button::Start), None] {
    let mut pad = InputState::IDLE;
    if let Some(button) = button {
        pad.set(button, true);
    }
    run.step(&PlayersInput::single(pad));
}
Goldens::new(&root, "pc")
    .check("pause", &run.frame())
    .unwrap();
```

```
cargo test -p my-game-pc                  # compare
TRINO_BLESS=1 cargo test -p my-game-pc    # write the PNGs again; or cargo trino test pc --bless
```

- **A failure** names the distance, its limit and the worst pixel, and leaves two files in
  `tests/golden/pc/actual/`: `pause.png`, the new picture, and `pause.diff.png`, where red is
  another color and yellow a small step. Look at them before writing the golden again.
- **The tolerance** is `Tolerance::DRIVERS` unless `.tolerance(..)` says otherwise: a mean
  difference of 1 (of 255) and 0.1 % of the pixels more than 32 apart, because two GPUs round
  differently. A change smaller than that passes: 77 pixels at 320x240. Tighten `far` where
  the thing under test is small.
- **What makes the frame the same every time** is the headless run: its own clock, no save, no
  settings of the player. A picture with the game's version or a random number in it is not one
  to keep.
- `run.second_screen()` gives the 3DS's touch screen, and any `(width, height, rgba)` can be
  compared as a frame is.
