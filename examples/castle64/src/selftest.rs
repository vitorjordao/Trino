//! Engine feature checks shared by every target's self-test: the PC test
//! suite runs them against the wgpu backend, the N64/3DS apps run them in
//! ares/Azahar (`cargo xtask test n64|3ds`) — same code, same expectations.
//!
//! Each check exercises one engine service through the portable traits
//! only, so a pass on a console proves the backend wiring (shim, asset
//! bake, loader) end to end.

// Tests sit beside what they check.
#![allow(clippy::items_after_test_module)]

use trino_core::HwTier;
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
use trino_core::Mat34;
use trino_core::PrecompileRequest;
use trino_core::math3d::{cos, sin};
use trino_core::{AlphaKey, ColorKey, Gradient, GradientMode, ParticleLook};
use trino_core::{
    BakedScene, BillboardParams, Blend, BlobId, Camera3, Cells, Color, DEFAULT_LIGHT,
    DetailTexture, Effect, Emitter, EntityStore, FontId, Impostor, InputState, Instance, Light,
    LocalLight, Material, ModelId, ModelParams, Palette, ParticleSystem, Platform, QualityPreset,
    QualitySettings, Rect, Renderer, Screen, Shading, ShadowCast, ShadowPlane, ShadowSettings,
    ShadowTier, SpriteId, SpriteParams, TexFilter, TextBuf, TextParams, Transform3, Vec2, Vec3,
};

/// The HUD font (also what the checks measure).
pub const FONT: FontId = FontId::from_path("fonts/trino5x7");
/// `assets/shared/data/selftest.txt`, declared as `[blobs.selftest]`.
pub const BLOB: BlobId = BlobId::from_path("blobs/selftest");
pub const BLOB_CONTENT: &[u8] = b"trino-blob-ok\n";
/// A 1x1 card textured with four colored quadrants (`[models.selftest_card]`).
pub const CARD: ModelId = ModelId::from_path("models/selftest_card");

/// Three cards as plants in one `TFOL` patch, ranks 0, 100 and 200.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
fn foliage_blob(wind: u8) -> [u8; 24 + 8 + 40 + 12 + 3 * 16] {
    use trino_core::foliage::{PATCH_SIZE, TFOL_MAGIC, TFOL_VERSION, pack_plant};
    let mut out = [0u8; 24 + 8 + 40 + 12 + 3 * 16];
    let mut at = 0;
    let mut put = |bytes: &[u8]| {
        out[at..at + bytes.len()].copy_from_slice(bytes);
        at += bytes.len();
    };
    let (min, max) = (Vec3::new(-0.6, 0.0, 0.0), Vec3::new(0.6, 0.0, 0.0));
    put(TFOL_MAGIC);
    put(&TFOL_VERSION.to_le_bytes());
    put(&1u16.to_le_bytes());
    for n in [1u32, 1, 3] {
        put(&n.to_le_bytes());
    }
    put(&PATCH_SIZE.to_le_bytes());
    // The species: the card, and how much the wind moves it.
    put(&CARD.0.to_le_bytes());
    put(&[wind, 0, 0, 0]);
    // The patch.
    put(&[0; 8]);
    for v in [min.x, min.y, min.z, max.x, max.y, max.z] {
        put(&v.to_le_bytes());
    }
    for v in [0u32, 1] {
        put(&v.to_le_bytes());
    }
    // Its one run.
    put(&[0; 4]);
    for v in [0u32, 3] {
        put(&v.to_le_bytes());
    }
    for (x, rank) in [(-0.6, 0), (0.0, 100), (0.6, 200)] {
        put(&pack_plant(
            (min, max),
            Vec3::new(x, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            0,
            0.4,
            [255, 255, 255],
            rank,
        ));
    }
    out
}

/// Foliage ([`trino_core::foliage`], issue #374): the plants of a blob drawn
/// near, thinned with distance, past their end and leaning in the wind. `Ok(false)` where
/// `read_pixel` is unsupported (the counts are still checked). The consoles
/// draw merged patches instead, so this is the PC's and the Web's.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn foliage(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    use trino_core::foliage::{Foliage, FoliageView};
    use trino_core::wind::Wind;
    let blob = foliage_blob(0);
    let plants = Foliage::parse(&blob).map_err(|_| "foliage: the blob did not parse")?;
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -2.0),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let near = FoliageView::new(camera.eye);
    let thinned = FoliageView {
        density: 0.5,
        near: 0.1,
        far: 10.0,
        ..near
    };
    let past = FoliageView { far: 1.0, ..near };
    let view = camera.view();
    let half = camera.fov_y * 0.5;
    let focal = cos(half) / sin(half) * screen.y * 0.5;
    let mut read = true;
    for (seen, want) in [(near, 3), (thinned, 2), (past, 0)] {
        let mut drawn = 0;
        for _ in 0..3 {
            renderer.begin_frame(Color::BLACK);
            renderer.set_camera(&camera);
            renderer.set_light(&DEFAULT_LIGHT);
            drawn = plants.draw(renderer, &seen);
            renderer.end_frame();
        }
        if drawn != want {
            return Err("foliage: a view drew the wrong number of plants");
        }
        // The card's green quadrant, up and to the right of each root.
        for (k, x) in [-0.6, 0.0, 0.6].into_iter().enumerate() {
            let v = view.transform_point(Vec3::new(x + 0.1, 0.1, -0.02));
            let (px, py) = (
                screen.x * 0.5 + v.x * focal / v.z,
                screen.y * 0.5 - v.y * focal / v.z,
            );
            let Some(got) = renderer.read_pixel(px as u32, py as u32) else {
                read = false;
                continue;
            };
            let lit = got.g > 40;
            if lit != ((k as u32) < want) {
                return Err("foliage: a plant is not where its view says");
            }
        }
    }
    // Where the tier sways, a wind leans the cards: the row through them
    // changes.
    if read && renderer.caps().wind_sway {
        let leaning = foliage_blob(255);
        let leaning = Foliage::parse(&leaning).map_err(|_| "foliage: the blob did not parse")?;
        let wind = Wind {
            strength: 8.0,
            gust: 0.0,
            flutter: 0.0,
            ..Wind::BREEZE
        };
        let v = view.transform_point(Vec3::new(0.0, 0.15, -0.02));
        let row = (screen.y * 0.5 - v.y * focal / v.z) as u32;
        let mut rows = [[0u8; 64]; 2];
        for (blown, out) in rows.iter_mut().enumerate() {
            for _ in 0..3 {
                renderer.begin_frame(Color::BLACK);
                renderer.set_camera(&camera);
                renderer.set_light(&DEFAULT_LIGHT);
                renderer.set_wind(0.0, (blown == 1).then_some(&wind));
                leaning.draw(renderer, &near);
                renderer.end_frame();
            }
            for (i, g) in out.iter_mut().enumerate() {
                let px = screen.x as u32 / 4 + i as u32 * (screen.x as u32 / 2) / 64;
                *g = renderer.read_pixel(px, row).map_or(0, |c| c.g);
            }
        }
        if rows[0] == rows[1] {
            return Err("foliage: the wind moved no plant");
        }
    }
    Ok(read)
}

/// Run every engine check; `Err` names the first failure.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn engine_checks(
    renderer: &mut dyn Renderer,
    platform: &mut dyn Platform,
) -> Result<(), &'static str> {
    // Progress markers make an emulator hang/crash point obvious in logs.
    platform.log("TRINO_STEP:text\n");
    text(renderer)?;
    platform.log("TRINO_STEP:blob\n");
    blob(platform)?;
    platform.log("TRINO_STEP:save\n");
    save(platform)?;
    platform.log("TRINO_STEP:save recovery\n");
    save_recovery(platform)?;
    platform.log("TRINO_STEP:save recovery passed\n");
    platform.log("TRINO_STEP:textured_3d\n");
    if textured_3d(renderer)? {
        platform.log("TRINO_STEP:textured_3d probed 4 quadrants\n");
    } else {
        platform.log("TRINO_STEP:textured_3d skipped (no read_pixel)\n");
    }
    platform.log("TRINO_STEP:texture filter and detail\n");
    if texture_detail(renderer)? {
        platform.log("TRINO_STEP:texture filter and detail probed\n");
    }
    platform.log("TRINO_STEP:texture formats\n");
    if texture_formats(renderer, platform)? {
        platform.log("TRINO_STEP:texture formats probed 9 formats\n");
    }
    platform.log("TRINO_STEP:billboards\n");
    if billboards(renderer)? {
        platform.log("TRINO_STEP:billboards probed\n");
    }
    platform.log("TRINO_STEP:occlusion\n");
    if occlusion(renderer)? {
        platform.log("TRINO_STEP:occlusion probed\n");
    }
    platform.log("TRINO_STEP:fill rect\n");
    if fill_rect(renderer)? {
        platform.log("TRINO_STEP:fill rect probed\n");
    }
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    {
        platform.log("TRINO_STEP:draw 2d\n");
        if draw_2d(renderer)? {
            platform.log("TRINO_STEP:draw 2d probed scissor, triangles and sprite filter\n");
        }
        platform.log("TRINO_STEP:liquid\n");
        if liquid(renderer)? {
            platform.log("TRINO_STEP:liquid probed\n");
        }
        platform.log("TRINO_STEP:toon\n");
        if toon(renderer)? {
            platform.log("TRINO_STEP:toon probed\n");
        }
        platform.log("TRINO_STEP:any scale\n");
        if any_scale(renderer)? {
            platform.log("TRINO_STEP:any scale probed\n");
        }
        platform.log("TRINO_STEP:draw order\n");
        if draw_order(renderer)? {
            platform.log("TRINO_STEP:draw order probed\n");
        }
        platform.log("TRINO_STEP:draw modes\n");
        if draw_modes(renderer)? {
            platform.log("TRINO_STEP:draw modes probed cutoff, back faces and multiply\n");
        }
        platform.log("TRINO_STEP:level fade\n");
        if level_fade(renderer)? {
            platform.log("TRINO_STEP:level fade probed two levels in the light of each tier\n");
        }
        platform.log("TRINO_STEP:runtime textures\n");
        if runtime_textures(renderer)? {
            platform.log("TRINO_STEP:runtime textures probed\n");
        }
        platform.log("TRINO_STEP:kept meshes\n");
        if kept_meshes(renderer)? {
            platform.log("TRINO_STEP:kept meshes probed a mesh at rest and a new version\n");
        }
        platform.log("TRINO_STEP:foliage\n");
        if foliage(renderer)? {
            platform.log("TRINO_STEP:foliage probed near, thinned and past the end\n");
        }
        platform.log("TRINO_STEP:linear sky\n");
        if crate::linear_sky::linear_sky(renderer)? {
            platform.log("TRINO_STEP:linear sky probed a table, a horizon, a cone and a pane\n");
        }
        platform.log("TRINO_STEP:surface maps\n");
        if crate::surface_maps::surface_maps(renderer)? {
            platform.log("TRINO_STEP:surface maps probed 48 cells of three cards\n");
        }
        platform.log("TRINO_STEP:parallax\n");
        if crate::parallax::parallax(renderer)? {
            platform.log("TRINO_STEP:parallax probed the march and past the fade\n");
        }
    }
    platform.log("TRINO_STEP:ui layout\n");
    if ui_layout(renderer, platform)? {
        platform.log("TRINO_STEP:ui layout probed focus, pad and touch\n");
    }
    platform.log("TRINO_STEP:i18n\n");
    if i18n(renderer, platform)? {
        platform.log("TRINO_STEP:i18n probed 3 languages\n");
    }
    platform.log("TRINO_STEP:dual screen\n");
    if dual_screen(renderer)? {
        platform.log("TRINO_STEP:dual screen probed both screens\n");
    } else if renderer.screen_size(Screen::Bottom).is_none() {
        platform.log("TRINO_STEP:dual screen single screen (collapsed)\n");
    }
    platform.log("TRINO_STEP:stereo\n");
    match stereo(renderer)? {
        StereoProbe::Eyes { gpu_draws } => platform.log(alloc_free_line(gpu_draws).as_str()),
        StereoProbe::Mono => platform.log("TRINO_STEP:stereo mono target (no stereo screen)\n"),
        StereoProbe::Skipped => platform.log("TRINO_STEP:stereo skipped (no read_pixel)\n"),
    }
    platform.log("TRINO_STEP:smooth skin\n");
    smooth_skin(renderer)?;
    platform.log("TRINO_STEP:palette\n");
    if palette(renderer)? {
        platform.log("TRINO_STEP:palette probed 3 slots\n");
    }
    platform.log("TRINO_STEP:instancing\n");
    if instancing(renderer)? {
        platform.log("TRINO_STEP:instancing probed\n");
    }
    platform.log("TRINO_STEP:dynamic mesh\n");
    match dynamic_mesh(renderer)? {
        DynamicProbe::Probed => {
            platform.log("TRINO_STEP:dynamic mesh probed two quads and a rewrite\n")
        }
        DynamicProbe::Skipped => platform.log("TRINO_STEP:dynamic mesh skipped (no read_pixel)\n"),
        DynamicProbe::NoneHere => platform.log("TRINO_STEP:dynamic mesh none on this target\n"),
    }
    match linear_light(renderer)? {
        DynamicProbe::Probed => {
            platform.log("TRINO_STEP:linear light ok (the core's color on a lit quad)\n")
        }
        DynamicProbe::Skipped => platform.log("TRINO_STEP:linear light skipped (no read_pixel)\n"),
        DynamicProbe::NoneHere => platform.log("TRINO_STEP:linear light none on this target\n"),
    }
    match lamp_shadow(renderer)? {
        DynamicProbe::Probed => {
            platform.log("TRINO_STEP:lamp shadow ok (a lamp blocked, let through and let go)\n")
        }
        // A browser: `apps/web` draws the same frames and reads them back
        // over the next ones, and fails the run where they are wrong.
        DynamicProbe::Skipped => {
            platform.log("TRINO_STEP:lamp shadow drawn (probed on a read back later)\n")
        }
        DynamicProbe::NoneHere => platform.log("TRINO_STEP:lamp shadow none on this target\n"),
    }
    // (PC and Web only: no byte of it in a console's image.)
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    match cascades(renderer)? {
        DynamicProbe::Probed => {
            platform.log("TRINO_STEP:cascades ok (a shadow near and one far, over kept maps)\n")
        }
        DynamicProbe::Skipped => {
            platform.log("TRINO_STEP:cascades drawn (probed on a read back later)\n")
        }
        DynamicProbe::NoneHere => platform.log("TRINO_STEP:cascades none on this target\n"),
    }
    match linear_blend(renderer)? {
        DynamicProbe::Probed => {
            platform.log("TRINO_STEP:linear blend ok (a panel and two panes)\n")
        }
        DynamicProbe::Skipped => platform.log("TRINO_STEP:linear blend skipped (no read_pixel)\n"),
        DynamicProbe::NoneHere => platform.log("TRINO_STEP:linear blend none on this target\n"),
    }
    platform.log("TRINO_STEP:render target\n");
    platform.log(match render_target(renderer)? {
        TargetProbe::Probed => {
            "TRINO_STEP:render target probed its picture on a sprite and a quad\n"
        }
        TargetProbe::Skipped => "TRINO_STEP:render target skipped (no read_pixel)\n",
        TargetProbe::NoneHere => "TRINO_STEP:render target none on this target\n",
    });
    platform.log("TRINO_STEP:mipmaps\n");
    platform.log(match mipmaps(renderer)? {
        MipProbe::Probed => "TRINO_STEP:mipmaps probed the far checker at its mean light\n",
        MipProbe::Skipped => "TRINO_STEP:mipmaps skipped (no read_pixel)\n",
        MipProbe::LevelZero => "TRINO_STEP:mipmaps level 0 only on this target\n",
    });
    platform.log("TRINO_STEP:additive\n");
    if additive(renderer)? {
        platform.log("TRINO_STEP:additive probed four quadrants\n");
    } else {
        platform.log("TRINO_STEP:additive skipped (no read_pixel)\n");
    }
    platform.log("TRINO_STEP:scroll clamp decal\n");
    if scroll_clamp_decal(renderer)? {
        platform.log("TRINO_STEP:scroll clamp decal probed both paths\n");
    } else {
        platform.log("TRINO_STEP:scroll clamp decal skipped (no read_pixel)\n");
    }
    platform.log("TRINO_STEP:camera\n");
    if camera(renderer)? {
        platform.log("TRINO_STEP:camera probed roll, world_to_screen and near plane\n");
    } else {
        platform.log("TRINO_STEP:camera skipped (no read_pixel)\n");
    }
    platform.log("TRINO_STEP:light terms\n");
    if light_terms(renderer)? {
        platform.log("TRINO_STEP:light terms probed sky, ground and rim\n");
    } else {
        platform.log("TRINO_STEP:light terms skipped (no read_pixel)\n");
    }
    platform.log("TRINO_STEP:local lights\n");
    if local_lights(renderer)? {
        platform.log("TRINO_STEP:local lights probed\n");
    }
    // Left out of the N64's ROM unless asked for (the `scene-lights` feature).
    #[cfg(any(not(target_os = "none"), feature = "scene-lights"))]
    {
        platform.log("TRINO_STEP:scene lights\n");
        if scene_lights(renderer)? {
            platform.log("TRINO_STEP:scene lights probed two of six and one gone\n");
        }
    }
    platform.log("TRINO_STEP:ambient occlusion\n");
    if ambient_occlusion(renderer)? {
        platform.log("TRINO_STEP:ambient occlusion probed\n");
    }
    platform.log("TRINO_STEP:post\n");
    if post(renderer)? {
        platform.log("TRINO_STEP:post probed grading and glow\n");
    }
    platform.log("TRINO_STEP:lut mix\n");
    if lut_mix(renderer)? {
        platform.log("TRINO_STEP:lut mix probed\n");
    } else {
        platform.log("TRINO_STEP:lut mix skipped (no read_pixel)\n");
    }
    platform.log("TRINO_STEP:shadows\n");
    if shadows(renderer, platform)? {
        platform.log("TRINO_STEP:shadows probed\n");
    }
    platform.log("TRINO_STEP:water\n");
    if water(renderer)? {
        platform.log("TRINO_STEP:water probed\n");
    }
    platform.log("TRINO_STEP:impostor\n");
    if impostor(renderer, platform)? {
        platform.log("TRINO_STEP:impostor probed\n");
    }
    platform.log("TRINO_STEP:particles\n");
    particles(renderer, platform)?;
    platform.log("TRINO_STEP:portals\n");
    portals(renderer, platform)?;
    platform.log("TRINO_STEP:math helpers\n");
    let math = math_helpers()?;
    log_math_helpers(platform, &math);
    platform.log("TRINO_STEP:physics\n");
    let probe = physics(platform)?;
    log_physics(platform, &probe);
    platform.log("TRINO_STEP:physics casts\n");
    physics_casts(platform)?;
    platform.log("TRINO_STEP:sim helpers\n");
    let sim = sim_helpers()?;
    log_sim_helpers(platform, &sim);
    // The N64 leaves the step out entirely, not even a log line: its base
    // console's heap has no bytes to spare (see `ribbon`).
    #[cfg(not(target_os = "none"))]
    {
        platform.log("TRINO_STEP:ribbon\n");
        let rb = ribbon(renderer)?;
        log_ribbon(platform, &rb);
    }
    platform.log("TRINO_STEP:faces\n");
    let fc = faces(renderer)?;
    log_faces(platform, &fc);
    #[cfg(any(not(target_os = "none"), feature = "springs-check"))]
    {
        platform.log("TRINO_STEP:helpers and springs\n");
        let hs = helpers_and_springs(renderer)?;
        log_helpers_and_springs(platform, &hs);
    }
    platform.log("TRINO_STEP:accessibility\n");
    if accessibility(renderer, platform)? {
        platform
            .log("TRINO_STEP:accessibility probed palette swap, outline, captions and contrast\n");
    }
    platform.log("TRINO_STEP:services\n");
    if services(renderer, platform)? {
        platform.log("TRINO_STEP:services probed list and toast\n");
    }
    platform.log("TRINO_STEP:clock rumble input\n");
    let cri = clock_rumble_input(platform)?;
    log_clock_rumble_input(platform, &cri);
    platform.log("TRINO_STEP:host services\n");
    let hs = host_services(platform)?;
    log_host_services(platform, &hs);
    platform.log("TRINO_STEP:hw tier\n");
    let tier = hw_tier(renderer, platform)?;
    log_tier(platform, &tier);
    platform.log("TRINO_STEP:painted masks\n");
    if painted_masks(renderer, platform)? {
        platform.log("TRINO_STEP:painted masks probed the painted card darker\n");
    } else {
        platform.log("TRINO_STEP:painted masks skipped (no read_pixel)\n");
    }
    platform.log("TRINO_STEP:quality\n");
    let q = quality(renderer, platform)?;
    log_quality(platform, &q);
    platform.log("TRINO_STEP:trace\n");
    let events = trace(renderer, platform)?;
    log_trace(platform, events);
    platform.log("TRINO_STEP:shader precompile\n");
    let warm = shader_precompile(renderer, platform)?;
    log_precompile(platform, &warm);
    // Fingers (issue #199). The N64 stores none, so it leaves the step out.
    #[cfg(not(target_os = "none"))]
    {
        platform.log("TRINO_STEP:touch\n");
        touch_replay()?;
        platform.log("TRINO_STEP:touch two fingers replayed to the PC's state\n");
    }
    #[cfg(target_os = "none")]
    platform.log("TRINO_STEP:touch left out on the N64\n");
    platform.log("TRINO_STEP:engine ok\n");
    Ok(())
}

/// The `touch` step's recording of two fingers, and the state a probe game
/// reaches with them, **both recorded on the PC**: every target with fingers
/// must write the same bytes and replay them to the same state (issue #199).
#[cfg(not(target_os = "none"))]
pub const TOUCH_RECORDING_HASH: u64 = 0x152e_a9dc_1106_22c5;
#[cfg(not(target_os = "none"))]
pub const TOUCH_STATE_HASH: u64 = 0x339c_5dfa_33d1_aeb6;

/// Hashes what it reads of the fingers and the pointer.
#[cfg(not(target_os = "none"))]
struct FingerProbe(trino_core::StateHasher);

#[cfg(not(target_os = "none"))]
impl trino_core::Game for FingerProbe {
    fn update(&mut self, input: &InputState, _: &mut dyn trino_core::Audio, _: f32) {
        let h = &mut self.0;
        for t in input.touches() {
            h.u32(t.id).u8(t.phase as u8).u8(t.screen).vec2(t.position);
        }
        h.bool(input.pointer_source() == trino_core::PointerSource::Touch)
            .u8(input.pointer_bits());
        if let Some(p) = input.pointer {
            h.vec2(p);
        }
    }

    fn render(&mut self, _: &mut dyn Renderer) {}

    fn state_hash(&self) -> Option<u64> {
        Some(self.0.value())
    }
}

/// Record two synthetic fingers (they land, move, lift and are cancelled)
/// and replay them: the recording's bytes and the final state are the PC's.
/// Returns the state's hash.
#[cfg(not(target_os = "none"))]
#[inline(never)]
pub fn touch_replay() -> Result<u64, &'static str> {
    use trino_core::replay::{HEADER_LEN, Header, Reader, Recorder, SliceSink};
    use trino_core::{Game, PlayersInput, StateHasher, TouchPoint, TouchTracker};

    const DT: f32 = 1.0 / 60.0;
    let mut fingers = TouchTracker::<Vec2>::new();
    let mut buf = [0u8; 1024];
    let mut sink = SliceSink::new(&mut buf);
    let mut game = FingerProbe(StateHasher::new());
    let mut rec = Recorder::begin(Header::new("touch", (320, 240), 1, 1), &mut sink);
    for frame in 0..8 {
        match frame {
            1 => {
                fingers.down(0, Vec2::new(10.5, 20.25));
                fingers.down(1, Vec2::new(-4.0, 200.0));
            }
            3 => fingers.moved(0, Vec2::new(64.0, 32.5)),
            5 => fingers.up(0, Vec2::new(64.0, 32.5)),
            6 => fingers.cancel(1),
            _ => {}
        }
        let mut input = InputState::IDLE;
        let finger = fingers.frame_into(&mut input, |position, _| TouchPoint {
            position,
            screen: 0,
            inside: position.x >= 0.0,
        });
        if frame > 0 {
            input.set_pointer_from_touch(finger);
        }
        game.update(&input, &mut Silent, DT);
        rec.frame(
            &mut sink,
            &PlayersInput::single(input),
            DT,
            game.state_hash(),
        );
    }
    let head = rec.finish_header();
    let len = sink.len;
    if sink.dropped > 0 {
        return Err("touch: the recording doesn't fit its buffer");
    }
    buf[..HEADER_LEN].copy_from_slice(&head);
    let bytes = &buf[..len];
    if StateHasher::new().bytes(bytes).value() != TOUCH_RECORDING_HASH {
        return Err("touch: the recording differs from the PC's");
    }
    let mut reader = Reader::new(bytes).map_err(|e| e.message())?;
    let mut replayed = FingerProbe(StateHasher::new());
    while let Some(frame) = reader.next_frame() {
        let frame = frame.map_err(|e| e.message())?;
        replayed.update(&frame.players.players[0], &mut Silent, frame.dt);
        if frame.hash != replayed.state_hash() {
            return Err("touch: the replay diverged");
        }
    }
    let hash = replayed.0.value();
    if hash != TOUCH_STATE_HASH {
        return Err("touch: the state differs from the PC's");
    }
    Ok(hash)
}

#[cfg(test)]
mod touch_tests {
    use super::*;

    #[test]
    fn two_fingers_replay_to_the_pinned_state() {
        assert_eq!(touch_replay(), Ok(TOUCH_STATE_HASH));
    }
}

/// The session name of the `trace` step's lines (`cargo xtask test`
/// collects it into `target/traces/<platform>-selftest.json`).
pub const TRACE_SESSION: &str = "selftest";

/// Zone and counter names the `trace` step records, which the hosts' tools
/// check in the collected trace.
pub const TRACE_NAMES: [&str; 6] = ["frame", "update", "physics", "render", "draws", "present"];

/// The timeline trace (issue #62, ADR 0030) in its exported form: a local
/// ring (not the global one a `--trace` build installs) records two frame
/// marks, nested zones timed by the platform's clock around real work (a
/// physics sweep, a rendered frame and its present), a counter from the
/// renderer's stats; its packet goes out as `TRINO_TRACE:` lines over
/// `platform.log` (the debug channel) and every line is read back as it is
/// written: sequence, check, base64, then the packet itself (names,
/// nesting, times in order, the platform tag). A second, tiny ring
/// overflows on purpose: it keeps the newest events and counts the rest.
/// Returns the events the packet carried.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn trace(
    renderer: &mut dyn Renderer,
    platform: &mut dyn Platform,
) -> Result<u32, &'static str> {
    use trino_core::trace::{EventKind, LINE_BYTES, Packet, TraceLine, TraceRing, track};

    // Wraparound: 6 events in a ring of 4.
    let mut small = TraceRing::<4>::new();
    for i in 0..6 {
        small.counter("n", track::CPU, i, i);
    }
    if small.len() != 4 || small.dropped() != 2 || small.events().next().map(|e| e.value) != Some(2)
    {
        return Err("trace: a full ring doesn't keep the newest events");
    }

    let clock = |p: &dyn Platform| p.now_micros() as u32;
    let mut ring = TraceRing::<32>::new();
    let t_frame = clock(platform);
    ring.frame(t_frame, 1);
    let t_update = clock(platform);
    ring.open(track::CPU);
    let t_physics = clock(platform);
    // Real work for the zone.
    let mut acc = 0.0f32;
    for i in 0..256 {
        acc += sin(i as f32 * 0.01) * cos(i as f32 * 0.02);
    }
    if !acc.is_finite() {
        return Err("trace: the timed work went wrong");
    }
    let t_physics_end = clock(platform);
    ring.zone("physics", track::CPU, t_physics, t_physics_end);
    ring.close(track::CPU);
    ring.zone("update", track::CPU, t_update, clock(platform));
    let t_render = clock(platform);
    renderer.begin_frame(Color::BLACK);
    renderer.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 0.0, -1.2),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    });
    renderer.set_light(&DEFAULT_LIGHT);
    renderer.draw_model(
        CARD,
        &Transform3::default(),
        Material::VertexLit,
        &ModelParams::DEFAULT,
    );
    ring.open(track::CPU);
    let t_present = clock(platform);
    renderer.end_frame();
    ring.zone("present", track::CPU, t_present, clock(platform));
    ring.close(track::CPU);
    // The finished frame's counters.
    let draws = renderer.stats().models;
    if draws != 1 {
        return Err("trace: the traced frame didn't draw its model");
    }
    ring.zone("render", track::CPU, t_render, clock(platform));
    ring.counter("draws", track::CPU, clock(platform), draws);
    ring.frame(clock(platform), 2);

    // Out over the debug channel, each line read back as written.
    struct Lines<'a> {
        platform: &'a dyn Platform,
        line: [u8; 192],
        len: usize,
        bytes: [u8; 1024],
        at: usize,
        next_seq: u32,
        err: Option<&'static str>,
    }
    impl core::fmt::Write for Lines<'_> {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            for &b in s.as_bytes() {
                if self.len == self.line.len() {
                    self.err = Some("trace: a line is too long");
                    return Err(core::fmt::Error);
                }
                self.line[self.len] = b;
                self.len += 1;
                if b != b'\n' {
                    continue;
                }
                let text = core::str::from_utf8(&self.line[..self.len]).unwrap_or("");
                self.platform.log(text);
                let mut chunk = [0u8; LINE_BYTES];
                let decoded = TraceLine::parse(text)
                    .filter(|l| l.session == TRACE_SESSION && l.seq == self.next_seq)
                    .map(|l| l.decode(&mut chunk));
                match decoded {
                    Some(Ok(n)) if self.at + n <= self.bytes.len() => {
                        self.bytes[self.at..self.at + n].copy_from_slice(&chunk[..n]);
                        self.at += n;
                    }
                    _ => {
                        self.err = Some("trace: a line doesn't read back");
                        return Err(core::fmt::Error);
                    }
                }
                self.next_seq += 1;
                self.len = 0;
            }
            Ok(())
        }
    }
    let mut lines = Lines {
        platform: &*platform,
        line: [0; 192],
        len: 0,
        bytes: [0; 1024],
        at: 0,
        next_seq: 0,
        err: None,
    };
    let held = ring.len();
    let want = ring.packet_len();
    let mut seq = 0;
    let target = platform.trace_platform();
    if ring
        .write_lines(target, TRACE_SESSION, &mut seq, &mut lines)
        .is_err()
    {
        return Err(lines.err.unwrap_or("trace: writing the lines failed"));
    }
    if lines.at != want || seq != lines.next_seq || seq as usize != want.div_ceil(LINE_BYTES) {
        return Err("trace: the lines don't carry the whole packet");
    }

    let (p, len) = Packet::parse(&lines.bytes[..lines.at]).map_err(|_| "trace: packet")?;
    if len != want || p.platform != target || p.dropped != 0 || p.event_count as usize != held {
        return Err("trace: the packet's header is wrong");
    }
    let mut names = [""; 8];
    for (i, n) in p.names().enumerate().take(8) {
        names[i] = n;
    }
    if p.name_count as usize != TRACE_NAMES.len() || TRACE_NAMES.iter().any(|n| !names.contains(n))
    {
        return Err("trace: the packet's names are wrong");
    }
    let find = |name: &str| {
        p.events()
            .find(|e| names[e.name as usize] == name && e.kind == EventKind::Zone as u8)
    };
    let (Some(update), Some(physics), Some(render), Some(present)) = (
        find("update"),
        find("physics"),
        find("render"),
        find("present"),
    ) else {
        return Err("trace: a zone is missing");
    };
    let inside = |inner: &trino_core::trace::TraceEvent, outer: &trino_core::trace::TraceEvent| {
        inner.ts >= outer.ts
            && inner.ts.wrapping_add(inner.value) <= outer.ts.wrapping_add(outer.value)
            && inner.depth == outer.depth + 1
    };
    if !inside(&physics, &update) || !inside(&present, &render) || render.ts < update.ts {
        return Err("trace: zones don't nest or follow each other");
    }
    let frames: [u32; 2] = {
        let mut f = p.events().filter(|e| e.kind == EventKind::Frame as u8);
        match (f.next(), f.next()) {
            (Some(a), Some(b)) if (a.value, b.value) == (1, 2) && b.ts >= a.ts => [a.ts, b.ts],
            _ => return Err("trace: the frame marks are wrong"),
        }
    };
    if render.ts.wrapping_add(render.value) > frames[1] {
        return Err("trace: the frame ends before its render");
    }
    let counter = p
        .events()
        .find(|e| e.kind == EventKind::Counter as u8)
        .ok_or("trace: no counter")?;
    if names[counter.name as usize] != "draws" || counter.value != draws {
        return Err("trace: the counter's value is wrong");
    }
    Ok(held as u32)
}

/// `TRINO_STEP:trace events=<n> instrumented=<0|1>` (whether this build
/// compiled the global zones in: `--trace`).
pub fn log_trace(platform: &dyn Platform, events: u32) {
    let mut line = TextBuf::<80>::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "TRINO_STEP:trace events={events} instrumented={}\n",
            trino_core::trace::ENABLED as u8
        ),
    );
    platform.log(line.as_str());
}

/// What the `shader precompile` step saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrecompileReport {
    /// Passes the warm-up built (0: nothing compiles at run time).
    pub passes: u32,
    pub threads: u32,
    /// Frames drawn while it ran (a loading screen's).
    pub frames: u32,
}

/// Pipeline precompilation (issue #101): a background
/// `precompile(EVERYTHING)` finishes while frames keep coming (a loading
/// screen), and a second request finds nothing left. The N64 and the 3DS
/// assemble their shaders at build time: 0 passes, done at once. The PC
/// builds its lazily created passes on worker threads. A browser says what
/// it has compiled only between tasks and this step runs within one, so
/// there the request is a `Blocking` one.
/// The wait is bounded by the platform's clock, never a frame count: a
/// software adapter (CI's WARP) compiles for seconds while empty frames
/// take microseconds.
pub fn shader_precompile(
    renderer: &mut dyn Renderer,
    platform: &mut dyn Platform,
) -> Result<PrecompileReport, &'static str> {
    const LIMIT_US: u64 = 300_000_000;
    let request = if cfg!(target_arch = "wasm32") {
        PrecompileRequest::EVERYTHING.blocking()
    } else {
        PrecompileRequest::EVERYTHING
    };
    let start = renderer.precompile(&request);
    let t0 = platform.now_micros();
    let mut frames = 0;
    while !renderer.precompile_status().is_done() {
        renderer.begin_frame(Color::rgb(0, 0, 0));
        renderer.end_frame();
        frames += 1;
        if platform.now_micros().saturating_sub(t0) > LIMIT_US {
            return Err("shader precompile: still running after 300 s");
        }
    }
    let done = renderer.precompile_status();
    // (`total` may move: a request behind the page's own, or the second turn
    // of this one, counts as one job until it starts.)
    if done.done != done.total || (done.total == 0) != (start.total == 0) {
        return Err("shader precompile: it ended with work left");
    }
    if done.total > 0 && done.threads == 0 {
        return Err("shader precompile: work without a worker");
    }
    if renderer.precompile(&PrecompileRequest::EVERYTHING).total != 0 {
        return Err("shader precompile: a second request found work left");
    }
    Ok(PrecompileReport {
        passes: done.total,
        threads: done.threads,
        frames,
    })
}

/// `TRINO_STEP:shader precompile passes=14 threads=7 frames=3`, or
/// `... built ahead` where nothing compiles at run time.
pub fn log_precompile(platform: &mut dyn Platform, r: &PrecompileReport) {
    let mut line: TextBuf<96> = TextBuf::new();
    let _ = if r.passes == 0 {
        core::fmt::Write::write_str(&mut line, "TRINO_STEP:shader precompile built ahead\n")
    } else {
        core::fmt::Write::write_fmt(
            &mut line,
            format_args!(
                "TRINO_STEP:shader precompile passes={} threads={} frames={}\n",
                r.passes, r.threads, r.frames
            ),
        )
    };
    platform.log(line.as_str());
}

/// Achievements, stats and presence (issue #61) through the `Platform`
/// defaults every backend serves with its `HostedServices`: castle64's
/// baked table (`assets/achievements.ron`), an unlock and its popup queue,
/// an increment-only stat reaching a threshold, the packed state written to
/// the real save medium and restored quietly (what a console game does),
/// presence kept as text, then the overlay's list and popup probed by
/// pixel. The platform's state is put back at the end. `Ok(false)` where
/// `read_pixel` is unsupported (after the non-pixel checks).
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn services(
    renderer: &mut dyn Renderer,
    platform: &mut dyn Platform,
) -> Result<bool, &'static str> {
    use trino_core::services::{AchievementTable, Presence};
    use trino_core::ui::NoStrings;
    use trino_core::{
        AchievementId, AchievementList, AchievementState, AchievementToast, Arg, OverlayStyle,
        StatId, StrKey,
    };

    // 1. The baked table.
    let table = AchievementTable::from_platform(platform)
        .ok_or("services: blob services/achievements missing or broken")?;
    let first = AchievementId::new("FIRST_COIN");
    if table.len() != 5
        || table.stat_count() != 2
        || table.index(first) != Some(0)
        || table
            .find(AchievementId::new("COINS_25"))
            .and_then(|a| a.stat)
            != Some(0)
        || !table
            .find(AchievementId::new("BOAR_STOMP"))
            .is_some_and(|a| a.hidden)
        || table.presence_key(StrKey::new("presence.stage")) != Some("presence.stage")
    {
        return Err("services: the baked table differs from assets/achievements.ron");
    }
    if platform.services().is_none() {
        return Err("services: the platform holds no services");
    }
    let saved = platform.achievements();
    platform.reset_achievements();
    while platform.next_unlock().is_some() {}

    // 2. Unlock once, one popup.
    platform.unlock(first);
    platform.unlock(first);
    platform.unlock(AchievementId::new("NOT_IN_THE_TABLE"));
    if !platform.is_unlocked(first)
        || platform.next_unlock() != Some(0)
        || platform.next_unlock().is_some()
    {
        return Err("services: an unlock is not kept once with one popup");
    }

    // 3. An increment-only stat and its threshold (COINS_25 at 25).
    let coins = StatId::new("COINS");
    platform.set_stat(coins, 24);
    platform.set_stat(coins, 10);
    if platform.stat(coins) != 24 || platform.is_unlocked(AchievementId::new("COINS_25")) {
        return Err("services: an increment-only stat went down or unlocked early");
    }
    platform.set_stat(coins, 25);
    if !platform.is_unlocked(AchievementId::new("COINS_25")) || platform.next_unlock() != Some(1) {
        return Err("services: a stat threshold did not unlock its achievement");
    }

    // 4. The save form through the real medium, restored quietly.
    let state = platform.achievements();
    let mut packed = [0u8; 32];
    let n = state.pack_for(&table, &mut packed);
    if n != AchievementState::packed_len(5, 2) {
        return Err("services: the packed state has the wrong size");
    }
    if platform.save_capacity() >= n {
        platform
            .save_write(&packed[..n])
            .map_err(|_| "services: save write")?;
        let mut back = [0u8; 32];
        let m = platform
            .save_read(&mut back)
            .map_err(|_| "services: save read")?;
        if m != n || back[..n] != packed[..n] {
            return Err("services: the save medium did not keep the packed state");
        }
    }
    let (read, _) = AchievementState::unpack(&packed[..n])
        .map_err(|_| "services: the packed state does not read back")?;
    platform.reset_achievements();
    platform.restore_achievements(&read);
    if platform.achievements() != state || platform.next_unlock().is_some() {
        return Err("services: a restored state differs or shows popups");
    }

    // 5. Presence, kept as text for a store.
    platform.set_presence(StrKey::new("presence.stage"), &[Arg::int("stage", 2)]);
    let want = Presence::new(StrKey::new("presence.stage"), &[Arg::int("stage", 2)]);
    if platform.services().map(|s| *s.presence()) != Some(want) {
        return Err("services: presence was not kept");
    }

    // 6. The overlay: the list over a magenta frame, then the popup.
    let style = OverlayStyle::DEFAULT;
    let mut list = AchievementList::new();
    for _ in 0..3 {
        renderer.begin_frame(Color::rgb(255, 0, 255));
        list.draw(renderer, &NoStrings, &table, &state, &style);
        renderer.end_frame();
    }
    let size = renderer
        .screen_size(Screen::Top)
        .ok_or("services: no screen size")?;
    let px = style.text_px(size.y);
    let safe = renderer.safe_area(Screen::Top);
    let inner = Vec2::new(
        size.x - (safe.left + safe.right) as f32,
        size.y - (safe.top + safe.bottom) as f32,
    );
    let (_, row) = AchievementList::rows(inner, px);
    let top = safe.top as f32 + 8.0 * px + 6.0 * px;
    // Row 0's panel at 70 % of its width, and the dimmed frame below the
    // last row (5 rows fit every target).
    let panel_at = (
        (safe.left as f32 + inner.x * 0.7) as u32,
        (top + row * 0.5) as u32,
    );
    let below = (
        (size.x * 0.5) as u32,
        (top + 5.5 * row).min(size.y - 2.0) as u32,
    );
    let (Some(panel), Some(dim)) = (
        renderer.read_pixel(panel_at.0, panel_at.1),
        renderer.read_pixel(below.0, below.1),
    ) else {
        // Restore before returning: no read-back on this backend.
        platform.reset_achievements();
        platform.restore_achievements(&saved);
        while platform.next_unlock().is_some() {}
        return Ok(false);
    };
    // Dimmed magenta: (51, 0, 51); the panel over it: about (30, 28, 45).
    if dim.g > 16 || dim.r < 25 || dim.r > 90 || dim.b < 25 {
        return Err("services: the list's background is not drawn");
    }
    if panel.g < 16 || panel.r > 60 || panel.b < 25 {
        return Err("services: the list's rows are not drawn");
    }
    let mut toast = AchievementToast::new();
    toast.push(0);
    toast.advance(1.0);
    let (r, shown) = toast.rect(size, px, &style);
    if shown != 1.0 {
        return Err("services: the popup did not slide in");
    }
    for _ in 0..3 {
        renderer.begin_frame(Color::BLACK);
        toast.draw(renderer, &NoStrings, &table, &style);
        renderer.end_frame();
    }
    let inside = renderer.read_pixel(
        (r.pos.x + r.size.x * 0.85) as u32,
        (r.pos.y + r.size.y * 0.3) as u32,
    );
    let outside = renderer.read_pixel(
        (r.pos.x + r.size.x * 0.5) as u32,
        (r.pos.y + r.size.y + 6.0 * px) as u32,
    );
    match (inside, outside) {
        (Some(i), Some(o)) if i.b > 25 && i.g > 16 && o.r < 12 && o.g < 12 && o.b < 12 => {}
        _ => return Err("services: the popup is not drawn where it says"),
    }

    platform.reset_achievements();
    platform.restore_achievements(&saved);
    while platform.next_unlock().is_some() {}
    Ok(true)
}

/// The quadrants in 16-bit color (no palette: they share TMEM with a
/// detail layer on the N64) and the detail layer, white left, gray right.
pub const QUADRANTS16: SpriteId = SpriteId::from_path("sprites/selftest_quadrants16");
pub const DETAIL: SpriteId = SpriteId::from_path("sprites/selftest_detail");

/// Texture filtering and the detail layer: the quadrant card magnified
/// (~11 px per texel), probed 2.6 px left of the red/green texel edge —
/// pure red with `TexFilter::Point`, a red/green blend with `Bilinear` (the
/// RDP's 3-point on the N64, whose texel centers sit half a texel off). Then the detail layer: the right half of the
/// card (gray detail) at half the color, the left half (white) at full.
/// `Ok(false)` where `read_pixel` is unsupported.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn texture_detail(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -1.2),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let view = camera.view();
    let half = camera.fov_y * 0.5;
    let focal = cos(half) / sin(half) * screen.y * 0.5;
    let draw = |r: &mut dyn Renderer, params: &ModelParams| {
        // Several identical frames: the 3DS LCD is double-buffered.
        for _ in 0..3 {
            r.begin_frame(Color::BLACK);
            r.set_camera(&camera);
            r.set_light(&DEFAULT_LIGHT);
            r.draw_model(CARD, &Transform3::default(), Material::VertexLit, params);
            r.end_frame();
        }
    };
    // Front face at z = -0.05; planar UVs u = x + 0.5, v = 0.5 - y.
    let probe = |r: &mut dyn Renderer, u: f32, v: f32| {
        let p = view.transform_point(Vec3::new(u - 0.5, 0.5 - v, -0.05));
        let x = screen.x * 0.5 + p.x * focal / p.z;
        let y = screen.y * 0.5 - p.y * focal / p.z;
        r.read_pixel(x as u32, y as u32)
    };
    let base = ModelParams {
        shading: Shading::Unlit,
        texture: Some(QUADRANTS16),
        ..ModelParams::DEFAULT
    };
    // Filter: 0.24 texel left of the edge between texels 7 (red) and 8.
    for (filter, mixed) in [(TexFilter::Point, false), (TexFilter::Bilinear, true)] {
        draw(renderer, &ModelParams { filter, ..base });
        let Some(c) = probe(renderer, 0.485, 0.25) else {
            return Ok(false);
        };
        // The RDP's bilinear centers its texels half a texel off the PC's
        // (ares: 74, 189, 0 here, the PC: ~180, 70, 0): both blend.
        if mixed && (c.r < 40 || c.g < 40) {
            return Err("texture filter: Bilinear did not blend the texel edge");
        }
        if !mixed && (c.r < 150 || c.g > 30) {
            return Err("texture filter: Point blended the texel edge");
        }
    }
    // Detail: halves the right column, keeps the left.
    draw(
        renderer,
        &ModelParams {
            filter: TexFilter::Point,
            detail: Some(DetailTexture::new(DETAIL, 0)),
            ..base
        },
    );
    let near = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 40;
    for (u, v, want) in [
        (0.25, 0.25, [255, 0, 0]),
        (0.75, 0.25, [0, 128, 0]),
        (0.25, 0.75, [0, 0, 255]),
        (0.75, 0.75, [128, 128, 128]),
    ] {
        let Some(c) = probe(renderer, u, v) else {
            return Ok(false);
        };
        if !(near(c.r, want[0]) && near(c.g, want[1]) && near(c.b, want[2])) {
            return Err("texture detail: the detail layer was not multiplied in");
        }
    }
    Ok(true)
}

/// One card per 3DS texture format (`[sprites.selftest_fmt_*]`, issue #52),
/// in manifest order with its TL, TR, BL, BR quadrants (`None` =
/// transparent). The N64 bakes every card as RGBA5551, which stores the same
/// colors, so each target expects this table.
pub const FORMAT_CARDS: [(SpriteId, [Option<[u8; 3]>; 4]); 9] = {
    const R: Option<[u8; 3]> = Some([255, 0, 0]);
    const G: Option<[u8; 3]> = Some([0, 255, 0]);
    const B: Option<[u8; 3]> = Some([0, 0, 255]);
    const W: Option<[u8; 3]> = Some([255, 255, 255]);
    const GRAY: Option<[u8; 3]> = Some([136, 136, 136]);
    const DARK: Option<[u8; 3]> = Some([68, 68, 68]);
    const BLACK: Option<[u8; 3]> = Some([0, 0, 0]);
    const CLEAR: Option<[u8; 3]> = None;
    [
        (
            SpriteId::from_path("sprites/selftest_fmt_rgba8"),
            [R, G, B, CLEAR],
        ),
        (
            SpriteId::from_path("sprites/selftest_fmt_rgb565"),
            [R, G, B, W],
        ),
        (
            SpriteId::from_path("sprites/selftest_fmt_rgba5551"),
            [R, G, B, CLEAR],
        ),
        (
            SpriteId::from_path("sprites/selftest_fmt_rgba4"),
            [R, G, B, CLEAR],
        ),
        (
            SpriteId::from_path("sprites/selftest_fmt_la8"),
            [W, GRAY, DARK, CLEAR],
        ),
        (
            SpriteId::from_path("sprites/selftest_fmt_l8"),
            [W, GRAY, DARK, BLACK],
        ),
        // A8 is a white mask on every target (the 3DS shim tints it).
        (
            SpriteId::from_path("sprites/selftest_fmt_a8"),
            [W, CLEAR, CLEAR, W],
        ),
        (
            SpriteId::from_path("sprites/selftest_fmt_etc1"),
            [R, G, B, W],
        ),
        (
            SpriteId::from_path("sprites/selftest_fmt_etc1a4"),
            [R, G, B, CLEAR],
        ),
    ]
};

/// [`FORMAT_CARDS`]' 3DS formats, for the failure log.
const FORMAT_NAMES: [&str; 9] = [
    "RGBA8", "RGB565", "RGBA5551", "RGBA4", "LA8", "L8", "A8", "ETC1", "ETC1A4",
];

/// Log a failed probe: format, 2D or 3D, quadrant, the color read and the
/// one expected.
fn log_probe(
    platform: &mut dyn Platform,
    i: usize,
    kind: &str,
    q: usize,
    got: Color,
    want: [u8; 3],
) {
    use core::fmt::Write;
    let mut line: TextBuf<96> = TextBuf::new();
    let _ = writeln!(
        line,
        "TRINO_STEP:texture formats {} {kind} q{q} got {},{},{} want {},{},{}",
        FORMAT_NAMES[i], got.r, got.g, got.b, want[0], want[1], want[2]
    );
    platform.log(line.as_str());
}

/// The texture-formats frame's background (a transparent texel shows it).
const FORMATS_BG: [u8; 3] = [96, 0, 96];
/// Its 3D cards: 0.45 m, 0.5 m apart, centered, 0.8 m below the axis.
const FORMAT_CARD_SCALE: f32 = 0.45;

fn formats_camera() -> Camera3 {
    Camera3 {
        eye: Vec3::new(0.0, 0.0, -3.0),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    }
}

/// 2D cards: 32 px, from x = 4, 35 px apart (fits the N64's 320).
fn format_sprite_at(i: usize) -> Vec2 {
    Vec2::new(4.0 + 35.0 * i as f32, 8.0)
}

fn format_card_at(i: usize) -> Vec3 {
    Vec3::new((i as f32 - 4.0) * 0.5, -0.8, 0.0)
}

/// The photo-like card of the 3DS golden: master, ETC1, RGBA4.
pub const FORMAT_PHOTOS: [SpriteId; 3] = [
    SpriteId::from_path("sprites/selftest_photo"),
    SpriteId::from_path("sprites/selftest_photo_etc1"),
    SpriteId::from_path("sprites/selftest_photo_rgba4"),
];

/// The texture-formats frame (three identical frames: the 3DS LCD is
/// double-buffered): every [`FORMAT_CARDS`] card as a sprite (top row) and
/// as a textured 3D card (bottom row). With `photos`, the middle row shows
/// [`FORMAT_PHOTOS`] side by side (ETC1 blocks, RGBA4 banding): the 3DS
/// self-test dumps that frame as the `texture_formats.png` golden.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn draw_texture_formats(renderer: &mut dyn Renderer, photos: bool) {
    let camera = formats_camera();
    for _ in 0..3 {
        renderer.begin_frame(Color::rgb(FORMATS_BG[0], FORMATS_BG[1], FORMATS_BG[2]));
        renderer.set_camera(&camera);
        renderer.set_light(&DEFAULT_LIGHT);
        for (i, (sprite, _)) in FORMAT_CARDS.iter().enumerate() {
            let s = FORMAT_CARD_SCALE;
            let transform = Transform3 {
                position: format_card_at(i),
                scale: Vec3::new(s, s, s),
                ..Transform3::default()
            };
            let params = ModelParams {
                shading: Shading::Unlit,
                texture: Some(*sprite),
                filter: TexFilter::Point,
                ..ModelParams::DEFAULT
            };
            renderer.draw_model(CARD, &transform, Material::VertexLit, &params);
        }
        for (i, (sprite, _)) in FORMAT_CARDS.iter().enumerate() {
            renderer.draw_sprite(*sprite, format_sprite_at(i), &SpriteParams::DEFAULT);
        }
        if photos {
            for (i, sprite) in FORMAT_PHOTOS.iter().enumerate() {
                let pos = Vec2::new(56.0 + 100.0 * i as f32, 56.0);
                renderer.draw_sprite(*sprite, pos, &SpriteParams::DEFAULT);
            }
        }
        renderer.end_frame();
    }
}

/// Texture formats: each [`FORMAT_CARDS`] card as a 2D sprite on a purple
/// background (top row: every quadrant, a transparent one must show the
/// background) and as a textured 3D card (bottom row: the opaque quadrants
/// only, since the 3D paths treat texture alpha differently). Catches a
/// format the shim samples wrong: an ignored ETC1A4 alpha, A8 drawn black,
/// L8 read as alpha, swapped channels. `Ok(false)` where `read_pixel` is
/// unsupported.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn texture_formats(
    renderer: &mut dyn Renderer,
    platform: &mut dyn Platform,
) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let camera = formats_camera();
    let view = camera.view();
    let half = camera.fov_y * 0.5;
    let focal = cos(half) / sin(half) * screen.y * 0.5;
    draw_texture_formats(renderer, false);
    let near = |c: Color, want: [u8; 3]| {
        let d = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 40;
        d(c.r, want[0]) && d(c.g, want[1]) && d(c.b, want[2])
    };
    // Quadrant centers: (u, v) in the card.
    const CENTERS: [(f32, f32); 4] = [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)];
    for (i, (_, quadrants)) in FORMAT_CARDS.iter().enumerate() {
        for (q, want) in quadrants.iter().enumerate() {
            let (u, v) = CENTERS[q];
            let p = format_sprite_at(i);
            let Some(c) = renderer.read_pixel((p.x + 32.0 * u) as u32, (p.y + 32.0 * v) as u32)
            else {
                return Ok(false);
            };
            if !near(c, want.unwrap_or(FORMATS_BG)) {
                log_probe(platform, i, "2D", q, c, want.unwrap_or(FORMATS_BG));
                return Err("texture formats: a 2D sprite sampled its format wrong");
            }
            let Some(want) = want else { continue };
            // Front face at z = -0.05; planar UVs u = x + 0.5, v = 0.5 - y.
            let local = Vec3::new(u - 0.5, 0.5 - v, -0.05);
            let world = Vec3::new(
                format_card_at(i).x + local.x * FORMAT_CARD_SCALE,
                format_card_at(i).y + local.y * FORMAT_CARD_SCALE,
                local.z * FORMAT_CARD_SCALE,
            );
            let p = view.transform_point(world);
            let x = screen.x * 0.5 + p.x * focal / p.z;
            let y = screen.y * 0.5 - p.y * focal / p.z;
            let Some(c) = renderer.read_pixel(x as u32, y as u32) else {
                return Ok(false);
            };
            if !near(c, *want) {
                log_probe(platform, i, "3D", q, c, *want);
                return Err("texture formats: a 3D texture sampled its format wrong");
            }
        }
    }
    Ok(true)
}

/// Textured 3D: draw the quadrant card face-on and read back one pixel per
/// quadrant. Catches unbound textures, flipped/rotated UVs and broken
/// texture paths per backend. Skipped (Ok) where `read_pixel` is
/// unsupported (returns `Ok(false)`; `Ok(true)` = probed). Uses `caps()`
/// for the screen size (console profiles).
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn textured_3d(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -1.2),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let params = ModelParams {
        shading: Shading::Unlit,
        ..ModelParams::DEFAULT
    };
    // Several identical frames: the 3DS LCD is double-buffered.
    for _ in 0..3 {
        renderer.begin_frame(Color::BLACK);
        renderer.set_camera(&camera);
        renderer.set_light(&DEFAULT_LIGHT);
        renderer.draw_model(CARD, &Transform3::default(), Material::VertexLit, &params);
        renderer.end_frame();
    }
    // Project probe points exactly like the T&L does.
    let view = camera.view();
    let half = camera.fov_y * 0.5;
    let focal = cos(half) / sin(half) * screen.y * 0.5;
    // Front face at z = -0.05; planar UVs u = x + 0.5, v = 0.5 - y.
    let probes = [
        (Vec3::new(-0.25, 0.25, -0.05), [255, 0, 0]), // u,v = .25,.25: TL red
        (Vec3::new(0.25, 0.25, -0.05), [0, 255, 0]),  // TR green
        (Vec3::new(-0.25, -0.25, -0.05), [0, 0, 255]), // BL blue
        (Vec3::new(0.25, -0.25, -0.05), [255, 255, 255]), // BR white
    ];
    for (world, want) in probes {
        let v = view.transform_point(world);
        let x = screen.x * 0.5 + v.x * focal / v.z;
        let y = screen.y * 0.5 - v.y * focal / v.z;
        let Some(got) = renderer.read_pixel(x as u32, y as u32) else {
            return Ok(false); // backend cannot read back
        };
        let close = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 48;
        if !(close(got.r, want[0]) && close(got.g, want[1]) && close(got.b, want[2])) {
            return Err("textured 3D: wrong color in a texture quadrant");
        }
    }
    Ok(true)
}

/// `Renderer::fill_rect`: an opaque red rectangle with a half-transparent
/// white one over its left half, on black. Probes the opaque part (red),
/// the blend (pink: red + white at 50%) and the outside (black). `Ok(false)`
/// where `read_pixel` is unsupported.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn fill_rect(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    let (w, h) = (caps.screen_width as f32, caps.screen_height as f32);
    let r = trino_core::Rect::new(w * 0.25, h * 0.25, w * 0.5, h * 0.5);
    let half = trino_core::Rect::new(w * 0.25, h * 0.25, w * 0.25, h * 0.5);
    // Several identical frames: the 3DS LCD is double-buffered.
    for _ in 0..3 {
        renderer.begin_frame(Color::BLACK);
        renderer.fill_rect(r, Color::rgb(255, 0, 0));
        renderer.fill_rect(half, Color::rgba(255, 255, 255, 128));
        renderer.end_frame();
    }
    let probes = [
        ((w * 0.6) as u32, (h * 0.5) as u32, [255, 0, 0]),
        ((w * 0.35) as u32, (h * 0.5) as u32, [255, 128, 128]),
        ((w * 0.1) as u32, (h * 0.1) as u32, [0, 0, 0]),
    ];
    for (x, y, want) in probes {
        let Some(got) = renderer.read_pixel(x, y) else {
            return Ok(false);
        };
        let close = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 40;
        if !(close(got.r, want[0]) && close(got.g, want[1]) && close(got.b, want[2])) {
            return Err("fill_rect: wrong color (opaque, blended or outside)");
        }
    }
    Ok(true)
}

/// The `any scale` step (ADR 0081): sheets under a matrix that stretches or
/// mirrors, lit square to their surface and showing the face they have.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn any_scale(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    // A console profile draws no dynamic mesh, and strict mode refuses one.
    if !caps.any_scale {
        return Ok(false);
    }
    for _ in 0..3 {
        any_scale_frame(renderer);
    }
    let size = (caps.screen_width.into(), caps.screen_height.into());
    check_any_scale(&caps, size, |x, y| renderer.read_pixel(x, y))
}

/// The sheets of the `any scale` step, from top to bottom: which way the
/// mesh faces (along Z) and its scale.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const SCALED_SHEETS: [(f32, [f32; 3]); 3] = [
    (-1.0, [3.0, 1.0, 1.0]),
    (-1.0, [3.0, -1.0, 1.0]),
    (1.0, [-3.0, -1.0, -1.0]),
];

/// One frame of the `any scale` step, for a caller that reads it back itself.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn any_scale_frame(renderer: &mut dyn Renderer) {
    use trino_core::{DynVertex, DynamicMesh, Mat34};
    renderer.begin_frame(Color::rgb(0, 0, 90));
    renderer.set_camera(&trino_core::render3d::Camera3 {
        eye: Vec3::new(0.0, 0.0, -4.0),
        target: Vec3::ZERO,
        fov_y: core::f32::consts::FRAC_PI_2,
        ..trino_core::render3d::Camera3::DEFAULT
    });
    renderer.set_light(&trino_core::Light {
        dir: Vec3::new(0.0, 0.0, 1.0),
        ambient: 0.0,
        ..trino_core::render3d::DEFAULT_LIGHT
    });
    for (i, (facing, s)) in SCALED_SHEETS.into_iter().enumerate() {
        // The plane z = x, square to (1, 0, -1), or its back.
        let n = Vec3::new(-facing, 0.0, facing).normalized();
        let v = [(-0.5, -0.5), (-0.5, 0.5), (0.5, 0.5), (0.5, -0.5)]
            .map(|(x, y)| DynVertex::new(Vec3::new(x, y, x), n, Color::WHITE));
        let front = [0, 1, 2, 0, 2, 3];
        let back = [0, 2, 1, 0, 3, 2];
        let mesh = DynamicMesh::new(&v, if facing < 0.0 { &front } else { &back });
        let m = Mat34::from_rotation_scale_translation(
            Vec3::ZERO,
            Vec3::new(s[0], s[1], s[2]),
            Vec3::new(0.0, 1.6 - 1.6 * i as f32, 0.0),
        );
        renderer.draw_mesh(&mesh, &m, &ModelParams::DEFAULT);
    }
    renderer.end_frame();
}

/// The pixels of an [`any_scale_frame`] drawn at `size`, `read` giving one:
/// `Ok(false)` where it can't, or the target doesn't promise it.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn check_any_scale(
    caps: &trino_core::Caps,
    size: (u32, u32),
    mut read: impl FnMut(u32, u32) -> Option<Color>,
) -> Result<bool, &'static str> {
    if !caps.any_scale {
        return Ok(false);
    }
    for i in 0..3 {
        let Some(got) = read(size.0 / 2, size.1 * (3 + 2 * i) / 10) else {
            return Ok(false);
        };
        // Each is the plane z = ±x/3 now, square to (±1, 0, -3)/√10: the
        // light along Z gives 3/√10 of white, 242. (By the matrix itself it
        // would be 1/√10, 81; inside out, the background.)
        if got.r.abs_diff(242) > 4 || got.b.abs_diff(242) > 4 {
            return Err(match i {
                0 => "any scale: a stretched sheet is lit wrong",
                1 => "any scale: a sheet mirrored on one axis",
                _ => "any scale: a sheet mirrored on three axes",
            });
        }
    }
    Ok(true)
}

/// The `draw order` step (ADR 0082): a far veil over near ink that blends at
/// full alpha, and the frame's limit of dynamic meshes.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn draw_order(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    let asked = renderer.set_dynamic_mesh_limit(1);
    if asked != (caps.max_dynamic_vertices > 0) as u32 {
        return Err("draw order: the limit granted");
    }
    if asked == 0 {
        return Ok(false);
    }
    draw_order_frame(renderer);
    let left_out = renderer.dropped_meshes().len();
    renderer.set_dynamic_mesh_limit(trino_core::dynamic_mesh::DEFAULT_MESHES_PER_FRAME);
    if left_out != 1 {
        return Err("draw order: the meshes left out");
    }
    for _ in 0..3 {
        draw_order_frame(renderer);
    }
    let size = (caps.screen_width.into(), caps.screen_height.into());
    check_draw_order(&caps, size, |x, y| renderer.read_pixel(x, y))
}

/// One frame of the `draw order` step, for a caller that reads it back itself.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn draw_order_frame(renderer: &mut dyn Renderer) {
    use trino_core::{DrawFlags, DynVertex, DynamicMesh, Mat34, Shading};
    renderer.begin_frame(Color::rgb(0, 0, 90));
    renderer.set_camera(&trino_core::render3d::Camera3 {
        eye: Vec3::new(0.0, 0.0, -4.0),
        target: Vec3::ZERO,
        fov_y: core::f32::consts::FRAC_PI_2,
        ..trino_core::render3d::Camera3::DEFAULT
    });
    let n = Vec3::new(0.0, 0.0, -1.0);
    let ink = ModelParams {
        flags: DrawFlags::BLEND,
        ..ModelParams::tinted(Color::rgb(16, 16, 18))
    };
    let veil = ModelParams::tinted(Color::rgba(200, 40, 20, 128)).with_order(1);
    for (z, params) in [(0.0, ink), (1.0, veil)] {
        let v = [(-1.0, -1.0), (-1.0, 1.0), (1.0, 1.0), (1.0, -1.0)]
            .map(|(x, y)| DynVertex::new(Vec3::new(x, y, z), n, Color::WHITE));
        let params = ModelParams {
            shading: Shading::Unlit,
            ..params
        };
        let mesh = DynamicMesh::new(&v, &[0, 1, 2, 0, 2, 3]);
        renderer.draw_mesh(&mesh, &Mat34::IDENTITY, &params);
    }
    renderer.end_frame();
}

/// The middle pixel of a [`draw_order_frame`] drawn at `size`, `read` giving
/// it: `Ok(false)` where it can't, or the target has no such order.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn check_draw_order(
    caps: &trino_core::Caps,
    size: (u32, u32),
    mut read: impl FnMut(u32, u32) -> Option<Color>,
) -> Result<bool, &'static str> {
    if !caps.draw_order {
        return Ok(false);
    }
    let Some(got) = read(size.0 / 2, size.1 / 2) else {
        return Ok(false);
    };
    // Half the veil over the ink. Without the mark the ink's depth hides the
    // veil; without the order the ink, nearer, covers it.
    if got.r.abs_diff(108) > 3 || got.g.abs_diff(28) > 3 || got.b.abs_diff(19) > 3 {
        return Err("draw order: the far veil isn't over the near ink");
    }
    Ok(true)
}

/// The `kept meshes` step (ADR 0095): a mesh sent once is drawn from what the
/// renderer holds, until its version changes.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn kept_meshes(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    if caps.max_dynamic_vertices == 0 {
        return Ok(false);
    }
    let size = (caps.screen_width.into(), caps.screen_height.into());
    let mut read = true;
    for moment in 0..KEPT_MESH_COLORS.len() {
        kept_meshes_frame(renderer, moment);
        read &= check_kept_meshes(&caps, size, moment, |x, y| renderer.read_pixel(x, y))?;
    }
    Ok(read)
}

/// What each moment of the `kept meshes` step shows.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const KEPT_MESH_COLORS: [Color; 2] = [Color::rgb(230, 120, 30), Color::rgb(30, 90, 220)];

/// One moment of the `kept meshes` step, for a caller that reads it back
/// itself: a sheet under a new version, then two frames that name the same
/// version over vertices of another color, which nobody may read.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn kept_meshes_frame(renderer: &mut dyn Renderer, moment: usize) {
    use trino_core::{DynVertex, DynamicMesh, Mat34, Shading};
    let n = Vec3::new(0.0, 0.0, -1.0);
    let params = ModelParams {
        shading: Shading::Unlit,
        ..ModelParams::DEFAULT
    };
    for color in [KEPT_MESH_COLORS[moment], Color::WHITE, Color::WHITE] {
        renderer.begin_frame(Color::BLACK);
        renderer.set_camera(&trino_core::render3d::Camera3 {
            eye: Vec3::new(0.0, 0.0, -4.0),
            target: Vec3::ZERO,
            fov_y: core::f32::consts::FRAC_PI_2,
            ..trino_core::render3d::Camera3::DEFAULT
        });
        let v = [(-1.0, -1.0), (-1.0, 1.0), (1.0, 1.0), (1.0, -1.0)]
            .map(|(x, y)| DynVertex::new(Vec3::new(x, y, 0.0), n, color));
        let mesh = DynamicMesh::new(&v, &[0, 1, 2, 0, 2, 3]).kept(0x7e57, moment as u64);
        renderer.draw_mesh(&mesh, &Mat34::IDENTITY, &params);
        renderer.end_frame();
    }
}

/// The middle pixel of a [`kept_meshes_frame`] drawn at `size`, `read` giving
/// it: `Ok(false)` where it can't, or the target draws no dynamic mesh.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn check_kept_meshes(
    caps: &trino_core::Caps,
    size: (u32, u32),
    moment: usize,
    mut read: impl FnMut(u32, u32) -> Option<Color>,
) -> Result<bool, &'static str> {
    if caps.max_dynamic_vertices == 0 {
        return Ok(false);
    }
    let Some(got) = read(size.0 / 2, size.1 / 2) else {
        return Ok(false);
    };
    let want = KEPT_MESH_COLORS[moment];
    let far = |a: u8, b: u8| a.abs_diff(b) > 2;
    if far(got.r, want.r) || far(got.g, want.g) || far(got.b, want.b) {
        return Err(if moment == 0 {
            "kept meshes: a mesh at rest isn't drawn from what was sent"
        } else {
            "kept meshes: a new version isn't drawn"
        });
    }
    Ok(true)
}

/// The `draw modes` step (ADR 0085): a cutoff the game picks, only the back
/// faces under a mirror, and a draw that multiplies.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn draw_modes(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    if !caps.draw_modes {
        return Ok(false);
    }
    for _ in 0..3 {
        draw_modes_frame(renderer);
    }
    let size = (caps.screen_width.into(), caps.screen_height.into());
    check_draw_modes(&caps, size, |x, y| renderer.read_pixel(x, y))
}

/// What the `draw modes` frame is cleared to.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const DRAW_MODES_BG: Color = Color::rgb(40, 120, 200);

/// One frame of the `draw modes` step, for a caller that reads it back itself.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn draw_modes_frame(renderer: &mut dyn Renderer) {
    use trino_core::{Blend, DynVertex, DynamicMesh, Mat34, Shading};
    renderer.begin_frame(DRAW_MODES_BG);
    renderer.set_camera(&trino_core::render3d::Camera3 {
        eye: Vec3::new(0.0, 0.0, -4.0),
        target: Vec3::ZERO,
        fov_y: core::f32::consts::FRAC_PI_2,
        ..trino_core::render3d::Camera3::DEFAULT
    });
    let n = Vec3::new(0.0, 0.0, -1.0);
    // A sheet facing the camera, two units a side, its texture upright.
    let sheet = [(-1.0, -1.0), (-1.0, 1.0), (1.0, 1.0), (1.0, -1.0)].map(|(x, y)| DynVertex {
        uv: Vec2::new(0.5 + 0.5 * x, 0.5 - 0.5 * y),
        ..DynVertex::new(Vec3::new(x, y, 0.0), n, Color::WHITE)
    });
    let front = DynamicMesh::new(&sheet, &[0, 1, 2, 0, 2, 3]);
    let back = DynamicMesh::new(&sheet, &[0, 2, 1, 0, 3, 2]);
    let leaf = front.textured(FORMAT_CARDS[0].0);
    let at = |x: f32, y: f32, scale: Vec3| {
        Mat34::from_rotation_scale_translation(Vec3::ZERO, scale, Vec3::new(x, y, 0.0))
    };
    let one = Vec3::new(1.0, 1.0, 1.0);
    // Red, green, blue and a clear quarter, the lower right one.
    let card = ModelParams {
        shading: Shading::Unlit,
        filter: TexFilter::Point,
        ..ModelParams::DEFAULT
    };
    renderer.set_alpha_cutoff(Some(0.0));
    renderer.draw_mesh(&leaf, &at(-1.5, 1.5, one), &card);
    renderer.set_alpha_cutoff(None);
    renderer.draw_mesh(&leaf, &at(1.5, 1.5, one), &card);
    let plain = |c: Color| ModelParams {
        shading: Shading::Unlit,
        ..ModelParams::tinted(c)
    };
    // Mirrored on one axis: outside stays outside.
    let mirror = Vec3::new(-1.0, 1.0, 1.0);
    renderer.set_back_faces(true);
    renderer.draw_mesh(&front, &at(-1.5, -1.5, mirror), &plain(Color::WHITE));
    renderer.draw_mesh(&back, &at(1.5, -1.5, mirror), &plain(Color::WHITE));
    renderer.set_back_faces(false);
    let stain = ModelParams {
        blend: Blend::Multiply,
        ..plain(Color::rgb(128, 255, 64))
    };
    let small = Vec3::new(0.3, 0.3, 1.0);
    renderer.draw_mesh(&front, &at(0.0, 0.0, small), &stain);
    renderer.end_frame();
}

/// The pixels of a [`draw_modes_frame`] drawn at `size`, `read` giving them:
/// `Ok(false)` where it can't, or the target ignores the three modes.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn check_draw_modes(
    caps: &trino_core::Caps,
    size: (u32, u32),
    mut read: impl FnMut(u32, u32) -> Option<Color>,
) -> Result<bool, &'static str> {
    if !caps.draw_modes {
        return Ok(false);
    }
    // World units at the sheets' depth to pixels: eight units high.
    let (w, h) = (size.0 as f32, size.1 as f32);
    let mut near = |x: f32, y: f32, want: Color| {
        let px = (w * 0.5 + x * h * 0.125) as u32;
        let py = (h * 0.5 - y * h * 0.125) as u32;
        read(px, py).map(|got| {
            got.r.abs_diff(want.r) <= 4
                && got.g.abs_diff(want.g) <= 4
                && got.b.abs_diff(want.b) <= 4
        })
    };
    let bg = DRAW_MODES_BG;
    // Where, the color, whether it must be that one, and what else it says.
    let probes = [
        (2.0, 1.0, bg, true, "draw modes: a hole without a cutoff"),
        (-1.0, 1.0, bg, false, "draw modes: a cutoff of nothing"),
        (-1.5, -1.5, bg, true, "draw modes: a mirrored front face"),
        (
            1.5,
            -1.5,
            Color::WHITE,
            true,
            "draw modes: a mirrored back face",
        ),
        (
            0.0,
            0.0,
            Color::rgb(20, 120, 50),
            true,
            "draw modes: a multiply draw",
        ),
    ];
    for (x, y, want, same, what) in probes {
        match near(x, y, want) {
            None => return Ok(false),
            Some(hit) if hit != same => return Err(what),
            _ => {}
        }
    }
    Ok(true)
}

/// The `level fade` step (ADR 0132): while one level of detail takes another's
/// place, each pixel is one of the two's, as `LodFade::has` says.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn level_fade(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    let size = (caps.screen_width.into(), caps.screen_height.into());
    Ok(level_fade_frame(renderer) && check_level_fade(size, |x, y| renderer.read_pixel(x, y))?)
}

/// How much of the level that comes is there in a [`level_fade_frame`].
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const LEVEL_FADE: u8 = 100;

/// One frame of the `level fade` step, for a caller that reads it back itself:
/// a red sheet that goes and a green one that comes, on the left under the
/// vertex light and on the right in linear light. `false` where a change of
/// level is at once.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn level_fade_frame(renderer: &mut dyn Renderer) -> bool {
    use trino_core::lit::LinearLight;
    use trino_core::{DynVertex, DynamicMesh, LodFade, Mat34, render3d::DEFAULT_LIGHT};
    if !renderer.set_lod_fade(None) {
        return false;
    }
    renderer.begin_frame(Color::rgb(0, 0, 90));
    renderer.set_camera(&trino_core::render3d::Camera3 {
        eye: Vec3::new(0.0, 0.0, -4.0),
        target: Vec3::ZERO,
        fov_y: core::f32::consts::FRAC_PI_2,
        ..trino_core::render3d::Camera3::DEFAULT
    });
    let light = trino_core::render3d::Light {
        dir: Vec3::new(0.0, 0.0, 1.0),
        ..DEFAULT_LIGHT
    };
    renderer.set_light(&light);
    for x in [-2.0, 2.0] {
        if x > 0.0 {
            renderer.set_linear_light(Some(&LinearLight::from_light(&light)));
        }
        for (color, out) in [
            (Color::rgb(230, 0, 0), true),
            (Color::rgb(0, 230, 0), false),
        ] {
            let n = Vec3::new(0.0, 0.0, -1.0);
            let v = [(-1.0, -1.0), (-1.0, 1.0), (1.0, 1.0), (1.0, -1.0)]
                .map(|(x, y)| DynVertex::new(Vec3::new(x, y, 0.0), n, color));
            let mesh = DynamicMesh::new(&v, &[0, 1, 2, 0, 2, 3]);
            let at = Mat34::from_rotation_scale_translation(
                Vec3::ZERO,
                Vec3::new(1.0, 1.0, 1.0),
                Vec3::new(x, 0.0, 0.0),
            );
            renderer.set_lod_fade(Some(LodFade {
                amount: LEVEL_FADE,
                out,
            }));
            renderer.draw_mesh(&mesh, &at, &ModelParams::DEFAULT);
        }
    }
    renderer.end_frame();
    true
}

/// The pixels of a [`level_fade_frame`] drawn at `size`, `read` giving them:
/// `Ok(false)` where it can't.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn check_level_fade(
    size: (u32, u32),
    mut read: impl FnMut(u32, u32) -> Option<Color>,
) -> Result<bool, &'static str> {
    let comes = trino_core::LodFade {
        amount: LEVEL_FADE,
        out: false,
    };
    // Eight units high at the sheets' depth.
    for x in [-2.0f32, 2.0] {
        let left = (size.0 as f32 * 0.5 + x * size.1 as f32 * 0.125) as u32;
        for k in 0..64 {
            let (px, py) = (left + k % 8, size.1 / 2 + k / 8);
            let Some(got) = read(px, py) else {
                return Ok(false);
            };
            let (shown, other) = if comes.has(px, py) {
                (got.g, got.r)
            } else {
                (got.r, got.g)
            };
            if shown < 100 || other > 8 || got.b > 8 {
                return Err(if x < 0.0 {
                    "level fade: the two levels don't share the pixels out"
                } else {
                    "level fade: in linear light the two levels don't share the pixels out"
                });
            }
        }
    }
    Ok(true)
}

/// The `runtime textures` step (ADR 0086): what a frame writes it shows, in
/// 2D and in 3D, the same version uploads nothing, and a target that makes
/// none says so.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn runtime_textures(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    use trino_core::TextureRefused;
    let caps = *renderer.caps();
    if caps.max_runtime_textures == 0 {
        let refused = write_canvas(renderer, 0) == Err(TextureRefused::Unsupported);
        return if refused && !renderer.destroy_texture(CANVAS) {
            Ok(false)
        } else {
            Err("runtime textures: a target that makes none took one")
        };
    }
    for version in 0..3 {
        runtime_textures_frame(renderer, version)?;
    }
    let size = (caps.screen_width.into(), caps.screen_height.into());
    let probed = check_runtime_textures(&caps, size, 2, |x, y| renderer.read_pixel(x, y))?;
    // The same version again: the same picture, and not a byte.
    runtime_textures_frame(renderer, 2)?;
    if renderer.stats().texture_upload_bytes != 0 {
        return Err("runtime textures: an unchanged one was uploaded");
    }
    if probed {
        check_runtime_textures(&caps, size, 2, |x, y| renderer.read_pixel(x, y))?;
    }
    if !renderer.destroy_texture(CANVAS) || renderer.texture_version(CANVAS).is_some() {
        return Err("runtime textures: the destroy");
    }
    renderer.begin_frame(Color::BLACK);
    renderer.end_frame();
    Ok(probed)
}

/// The texture the `runtime textures` step writes.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const CANVAS: SpriteId = SpriteId::from_path("runtime/selftest");

/// The left and the right half of the step's picture `version`.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
fn canvas_colors(version: u64) -> [Color; 2] {
    let v = (version % 3) as u8;
    [
        Color::rgb(250 - v * 100, 40, 60 * v),
        Color::rgb(30, 90 * v, 240),
    ]
}

/// How wide it is: version 1 is written over version 0's texture, version 2
/// needs another.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
fn canvas_width(version: u64) -> u32 {
    [4, 4, 8][(version % 3) as usize]
}

/// Write its two halves.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
fn write_canvas(
    renderer: &mut dyn Renderer,
    version: u64,
) -> Result<trino_core::TextureWrite, trino_core::TextureRefused> {
    let (w, h) = (canvas_width(version) as usize, 4);
    let colors = canvas_colors(version);
    let mut rgba = [255u8; 8 * 4 * 4];
    for (i, p) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let c = colors[(i % w * 2 / w).min(1)];
        *p = [c.r, c.g, c.b, 255];
    }
    let image = trino_core::TextureImage {
        width: w as u32,
        height: h as u32,
        rgba: &rgba[..w * h * 4],
    };
    renderer.write_texture(CANVAS, &image, version)
}

/// One frame of the `runtime textures` step, for a caller that reads it back
/// itself: picture `version` on a sheet, and as a sprite in the corner.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn runtime_textures_frame(
    renderer: &mut dyn Renderer,
    version: u64,
) -> Result<(), &'static str> {
    use trino_core::{DynVertex, DynamicMesh, Mat34};
    renderer.begin_frame(Color::rgb(0, 60, 0));
    renderer.set_camera(&trino_core::render3d::Camera3 {
        eye: Vec3::new(0.0, 0.0, -4.0),
        target: Vec3::ZERO,
        fov_y: core::f32::consts::FRAC_PI_2,
        ..trino_core::render3d::Camera3::DEFAULT
    });
    if write_canvas(renderer, version).is_err() {
        return Err("runtime textures: a write was refused");
    }
    let n = Vec3::new(0.0, 0.0, -1.0);
    let v = [(-1.0, -1.0), (-1.0, 1.0), (1.0, 1.0), (1.0, -1.0)].map(|(x, y)| DynVertex {
        uv: Vec2::new(0.5 + 0.5 * x, 0.5 - 0.5 * y),
        ..DynVertex::new(Vec3::new(x, y, 0.0), n, Color::WHITE)
    });
    let params = ModelParams {
        shading: Shading::Unlit,
        filter: TexFilter::Point,
        ..ModelParams::DEFAULT
    };
    let mesh = DynamicMesh::new(&v, &[0, 1, 2, 0, 2, 3]).textured(CANVAS);
    renderer.draw_mesh(&mesh, &Mat34::IDENTITY, &params);
    let sprite = SpriteParams {
        scale: Vec2::new(4.0, 4.0),
        ..SpriteParams::DEFAULT
    };
    renderer.draw_sprite(CANVAS, Vec2::ZERO, &sprite);
    renderer.end_frame();
    Ok(())
}

/// The pixels of a [`runtime_textures_frame`] of `version` drawn at `size`,
/// `read` giving them: `Ok(false)` where it can't.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn check_runtime_textures(
    caps: &trino_core::Caps,
    size: (u32, u32),
    version: u64,
    mut read: impl FnMut(u32, u32) -> Option<Color>,
) -> Result<bool, &'static str> {
    if caps.max_runtime_textures == 0 {
        return Ok(false);
    }
    let [left, right] = canvas_colors(version);
    // Half a unit beside the middle, eight units high; the sprite is 16
    // pixels wide at least.
    let (x, y, d) = (size.0 / 2, size.1 / 2, size.1 / 16);
    let wide = canvas_width(version) * 4;
    let probes = [
        (x - d, y, left, "runtime textures: the model"),
        (x + d, y, right, "runtime textures: the model"),
        (2, 8, left, "runtime textures: the sprite"),
        (wide - 3, 8, right, "runtime textures: the sprite"),
    ];
    for (x, y, want, what) in probes {
        let Some(got) = read(x, y) else {
            return Ok(false);
        };
        let off = |a: u8, b: u8| a.abs_diff(b) > 3;
        if off(got.r, want.r) || off(got.g, want.g) || off(got.b, want.b) {
            return Err(what);
        }
    }
    Ok(true)
}

/// The stylized toon shading frames checked on both PC and Web (issue #400,
/// ADR 0115): base light (`false`) and linear light (`true`).
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub const TOON_FRAMES: [bool; 2] = [false, true];

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const TOON_CAM: trino_core::render3d::Camera3 = trino_core::render3d::Camera3 {
    eye: Vec3::new(0.0, 0.0, -3.5),
    target: Vec3::ZERO,
    fov_y: 45.0 * core::f32::consts::PI / 180.0,
    ..trino_core::render3d::Camera3::DEFAULT
};

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const TOON_LIGHT: trino_core::render3d::Light = trino_core::render3d::Light {
    dir: Vec3::new(-1.0, 0.0, 0.0),
    ..trino_core::DEFAULT_LIGHT
};

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const TOON_CLEAR: Color = Color::rgb(10, 20, 30);

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const TOON_BASE: Color = Color::rgb(220, 180, 140);

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const TOON_STRIP_RAMP: trino_core::Ramp = trino_core::Ramp {
    shade: Color::rgb(110, 85, 145),
    at: 0.45,
    soft: 0.12,
    bias: trino_core::RampBias::None,
};

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const TOON_CUBE_SURFACE: trino_core::ToonSurface = trino_core::ToonSurface {
    ramp: Some(trino_core::Ramp {
        shade: Color::rgb(120, 80, 100),
        at: 0.45,
        soft: 0.0,
        bias: trino_core::RampBias::None,
    }),
    outline: Some(trino_core::HullOutline {
        color: Color::rgb(20, 220, 60),
        px: 6.0,
        width: trino_core::OutlineWidth::Even,
        min_px: 3.0,
        max_px: 12.0,
    }),
};

/// Five flat cards covering shade, soft smoothstep ramp and lit (`n · l`),
/// paired with their horizontal center `x`.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const TOON_CARDS: [(f32, f32); 5] = [
    (-1.0, 0.0),
    (-0.5, 0.38),
    (0.0, 0.45),
    (0.5, 0.52),
    (1.0, 0.90),
];

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const TOON_CARD_Y: (f32, f32) = (0.18, 0.88);
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const TOON_CUBE_Y: f32 = -0.56;
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const TOON_CUBE_H: f32 = 0.40;

/// Draw one frame of the stylized toon shading step (base light when
/// `!linear`, linear-light tier when `linear`), for a caller that reads it
/// back asynchronously (browsers) or synchronously (PC).
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn toon_frame(renderer: &mut dyn Renderer, linear: bool) -> Result<(), &'static str> {
    use trino_core::lit::LinearLight;
    use trino_core::{DynVertex, DynamicMesh, Mat34, ModelParams, ToonSurface};

    let caps = *renderer.caps();
    if !caps.toon {
        let none = renderer.toon(&TOON_CUBE_SURFACE).is_none();
        return none
            .then_some(())
            .ok_or("toon: handed out an id where caps.toon is false");
    }

    // Top row: five flat cards whose constant unit normals sample the full
    // diffuse ramp (shade, soft smoothstep transition, lit) cleanly.
    let mut card_verts = [DynVertex::new(Vec3::ZERO, Vec3::ZERO, TOON_BASE); 20];
    let mut card_idxs = [0u16; 30];
    let hw = 0.20f32;
    let (y0, y1) = TOON_CARD_Y;
    for (k, &(cx, d)) in TOON_CARDS.iter().enumerate() {
        let nz = -trino_core::math3d::sqrt((1.0 - d * d).max(0.0));
        let n = Vec3::new(d, 0.0, nz);
        let v = k * 4;
        card_verts[v] = DynVertex::new(Vec3::new(cx - hw, y0, 0.0), n, TOON_BASE);
        card_verts[v + 1] = DynVertex::new(Vec3::new(cx - hw, y1, 0.0), n, TOON_BASE);
        card_verts[v + 2] = DynVertex::new(Vec3::new(cx + hw, y1, 0.0), n, TOON_BASE);
        card_verts[v + 3] = DynVertex::new(Vec3::new(cx + hw, y0, 0.0), n, TOON_BASE);
        let b = v as u16;
        let i = k * 6;
        card_idxs[i..i + 6].copy_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
    }

    // Bottom center: closed cube rotated 45 deg around Y so the right front
    // face catches the sun (+X) and the left front face is shaded, plus an
    // inverted-hull outline around its silhouette.
    let h = TOON_CUBE_H;
    let mut verts = [DynVertex::new(Vec3::ZERO, Vec3::ZERO, TOON_BASE); 24];
    let mut idxs = [0u16; 36];
    let faces: [(Vec3, [Vec3; 4]); 6] = [
        (
            Vec3::new(0.0, 0.0, -1.0),
            [
                Vec3::new(-h, -h, -h),
                Vec3::new(-h, h, -h),
                Vec3::new(h, h, -h),
                Vec3::new(h, -h, -h),
            ],
        ),
        (
            Vec3::new(0.0, 0.0, 1.0),
            [
                Vec3::new(h, -h, h),
                Vec3::new(h, h, h),
                Vec3::new(-h, h, h),
                Vec3::new(-h, -h, h),
            ],
        ),
        (
            Vec3::new(1.0, 0.0, 0.0),
            [
                Vec3::new(h, -h, -h),
                Vec3::new(h, h, -h),
                Vec3::new(h, h, h),
                Vec3::new(h, -h, h),
            ],
        ),
        (
            Vec3::new(-1.0, 0.0, 0.0),
            [
                Vec3::new(-h, -h, h),
                Vec3::new(-h, h, h),
                Vec3::new(-h, h, -h),
                Vec3::new(-h, -h, -h),
            ],
        ),
        (
            Vec3::new(0.0, 1.0, 0.0),
            [
                Vec3::new(-h, h, -h),
                Vec3::new(-h, h, h),
                Vec3::new(h, h, h),
                Vec3::new(h, h, -h),
            ],
        ),
        (
            Vec3::new(0.0, -1.0, 0.0),
            [
                Vec3::new(-h, -h, h),
                Vec3::new(-h, -h, -h),
                Vec3::new(h, -h, -h),
                Vec3::new(h, -h, h),
            ],
        ),
    ];
    for (f, (n, corners)) in faces.iter().enumerate() {
        let v = f * 4;
        for (k, &p) in corners.iter().enumerate() {
            verts[v + k] = DynVertex::new(p, *n, TOON_BASE);
        }
        let i = f * 6;
        let b = v as u16;
        idxs[i..i + 6].copy_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
    }
    let c = core::f32::consts::FRAC_1_SQRT_2;
    let turned = Mat34 {
        m: [
            [c, 0.0, c, 0.0],
            [0.0, 1.0, 0.0, TOON_CUBE_Y],
            [-c, 0.0, c, 0.0],
        ],
    };

    let lin = LinearLight::from_light(&TOON_LIGHT);
    renderer.begin_frame(TOON_CLEAR);
    renderer.set_camera(&TOON_CAM);
    renderer.set_light(&TOON_LIGHT);
    renderer.set_linear_light(linear.then_some(&lin));
    let p_strip = ToonSurface::with_ramp(TOON_STRIP_RAMP).over(renderer, &ModelParams::DEFAULT);
    let p_cube = TOON_CUBE_SURFACE.over(renderer, &ModelParams::DEFAULT);
    if p_strip.layers.is_none() || p_cube.layers.is_none() {
        renderer.end_frame();
        renderer.set_linear_light(None);
        return Err("toon: renderer returned no id on native profile");
    }
    renderer.draw_mesh(
        &DynamicMesh::new(&card_verts, &card_idxs),
        &Mat34::IDENTITY,
        &p_strip,
    );
    renderer.draw_mesh(&DynamicMesh::new(&verts, &idxs), &turned, &p_cube);
    renderer.end_frame();
    renderer.set_linear_light(None);
    Ok(())
}

/// Probe a [`toon_frame`] against the core CPU reference (`Ramp::shade` /
/// `Ramp::shade_linear`) within 2/255 across all 5 ramp cards, the turned
/// cube's two bands, and the inverted-hull outline ring. Returns `Ok(None)`
/// where pixels cannot be read back or `!caps.toon`, or `Ok(Some((max_diff,
/// probed_pixels)))` on success.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn check_toon(
    caps: &trino_core::Caps,
    linear: bool,
    size: (u32, u32),
    mut read: impl FnMut(u32, u32) -> Option<Color>,
) -> Result<Option<(u8, u32)>, &'static str> {
    if !caps.toon {
        return Ok(None);
    }
    let Some(bg) = read(2, 2) else {
        return Ok(None);
    };
    let diff = |a: Color, b: Color| {
        a.r.abs_diff(b.r)
            .max(a.g.abs_diff(b.g))
            .max(a.b.abs_diff(b.b))
    };
    let near = |a: Color, b: Color, tol: u8| diff(a, b) <= tol;
    if !near(bg, TOON_CLEAR, 2) {
        return Err("toon: corner is not clear");
    }

    let expected = |ramp: trino_core::Ramp, diffuse: f32| -> Color {
        let base = [
            TOON_BASE.r as f32 / 255.0,
            TOON_BASE.g as f32 / 255.0,
            TOON_BASE.b as f32 / 255.0,
        ];
        let out = if linear {
            let lin_base = base.map(trino_core::post::decode);
            ramp.shade_linear(lin_base, diffuse, 0.0)
                .map(trino_core::post::encode)
        } else {
            ramp.shade(base, diffuse)
        };
        Color::rgb(
            (out[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            (out[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            (out[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        )
    };

    let mut max_diff = 0u8;
    let mut probed = 0u32;
    let screen = Vec2::new(size.0 as f32, size.1 as f32);
    let card_cy = 0.5 * (TOON_CARD_Y.0 + TOON_CARD_Y.1);
    for &(cx, diffuse) in &TOON_CARDS {
        let pt = TOON_CAM
            .world_to_screen(Vec3::new(cx, card_cy, 0.0), screen)
            .ok_or("toon: card projection failed")?;
        let want = expected(TOON_STRIP_RAMP, diffuse);
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                let px = (pt.x as i32 + dx).clamp(0, size.0 as i32 - 1) as u32;
                let py = (pt.y as i32 + dy).clamp(0, size.1 as i32 - 1) as u32;
                let got = read(px, py).ok_or("toon: read")?;
                let d = diff(got, want);
                max_diff = max_diff.max(d);
                probed += 1;
                if d > 2 {
                    return Err(if linear {
                        "toon: linear ramp card over 2/255 off CPU reference"
                    } else {
                        "toon: base ramp card over 2/255 off CPU reference"
                    });
                }
            }
        }
    }

    let cube_ramp = TOON_CUBE_SURFACE.ramp.unwrap();
    let want_shade = expected(cube_ramp, 0.0);
    let want_lit = expected(cube_ramp, core::f32::consts::FRAC_1_SQRT_2);
    let half_face = TOON_CUBE_H * core::f32::consts::FRAC_1_SQRT_2;
    let left_pt = TOON_CAM
        .world_to_screen(Vec3::new(-half_face, TOON_CUBE_Y, -half_face), screen)
        .ok_or("toon: cube left projection failed")?;
    let right_pt = TOON_CAM
        .world_to_screen(Vec3::new(half_face, TOON_CUBE_Y, -half_face), screen)
        .ok_or("toon: cube right projection failed")?;
    let left = read(left_pt.x as u32, left_pt.y as u32).ok_or("toon: read")?;
    let right = read(right_pt.x as u32, right_pt.y as u32).ok_or("toon: read")?;
    let dl = diff(left, want_shade);
    let dr = diff(right, want_lit);
    max_diff = max_diff.max(dl).max(dr);
    probed += 2;
    if dl > 2 {
        return Err("toon: shaded band over 2/255 off CPU reference");
    }
    if dr > 2 {
        return Err("toon: lit band over 2/255 off CPU reference");
    }

    let outline_c = TOON_CUBE_SURFACE.outline.unwrap().color;
    let cy = right_pt.y as u32;
    let mut outline_px = 0u32;
    for x in (size.0 / 2)..size.0 {
        let px = read(x, cy).ok_or("toon: read")?;
        if near(px, outline_c, 2) {
            outline_px += 1;
        }
    }
    if outline_px < 2 {
        return Err("toon: missing inverted-hull outline around silhouette");
    }
    Ok(Some((max_diff, probed)))
}

/// The stylized toon shading step (issue #400, ADR 0115): base light and
/// linear light frames, each probed against `trino_core::Ramp` within 2/255
/// plus the inverted-hull outline ring. Skips on consoles (`!caps.toon`).
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn toon(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    let size = renderer.screen_size(renderer.screen()).unwrap_or(Vec2::new(
        caps.screen_width as f32,
        caps.screen_height as f32,
    ));
    let sz = (size.x as u32, size.y as u32);
    let mut probed = false;
    for linear in TOON_FRAMES {
        for _ in 0..3 {
            toon_frame(renderer, linear)?;
        }
        if check_toon(&caps, linear, sz, |x, y| renderer.read_pixel(x, y))?.is_none() {
            return Ok(false);
        }
        probed = true;
    }
    Ok(probed)
}

/// The stylized liquids' step (ADR 0073): three pieces of one liquid, each
/// pixel probed against `trino_core::liquid`.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn liquid(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    for _ in 0..3 {
        liquid_frame(renderer)?;
    }
    let size = (caps.screen_width.into(), caps.screen_height.into());
    check_liquid(&caps, size, |x, y| renderer.read_pixel(x, y))
}

/// The pieces of the `liquid` step, side by side: calm, painted, and shaded
/// by the linear tier (its tones meet in linear light). What each vertex of
/// a piece says: foam, turbulence, speed, cut.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const LIQUID_PIECES: [(f32, [u8; 4]); 3] = [
    (-0.85, [255; 4]),
    (0.0, [150, 200, 160, 255]),
    (0.85, [255; 4]),
];
/// Half a piece's width and height, 1 m from the eye.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const LIQUID_HALF: Vec2 = Vec2::new(0.4, 0.8);
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const LIQUID_TIME: f32 = 2.6;
/// The mask: 4 x 4 cells of 16 pixels.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const LIQUID_MASK: trino_core::RenderTarget =
    trino_core::RenderTarget::new("targets/selftest-liquid", 64, 64);

/// The flat color of a cell of the mask.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const fn liquid_cell(x: i32, y: i32) -> Color {
    let v = (x.rem_euclid(4) + y.rem_euclid(4) * 4) as u32;
    Color::rgb(
        (v * 7 % 16 * 17) as u8,
        (v * 11 % 16 * 17) as u8,
        (v * 5 % 16 * 17) as u8,
    )
}

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
fn liquid_of(piece: usize) -> trino_core::Liquid {
    use trino_core::{Cut, Liquid, LiquidStreaks};
    let l = Liquid::DEFAULT;
    Liquid {
        mask: LIQUID_MASK.sprite,
        painted: piece == 1,
        speed: 0.37,
        deep: Color::rgb(60, 10, 40),
        mid: Color::rgb(200, 70, 20),
        light: Color::rgb(250, 210, 90),
        body: [0.6, 0.5],
        veins: 0.4,
        churn: 0.2,
        cuts: [Cut::new(0.2, 0.4), Cut::new(0.6, 0.5)],
        streaks: LiquidStreaks {
            color: Color::rgb(90, 220, 250),
            amount: 0.7,
            cut: Cut::new(0.2, 0.7),
            gate: Cut::new(0.1, 0.8),
        },
        ..l
    }
}

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const LIQUID_CAMERA: trino_core::render3d::Camera3 = trino_core::render3d::Camera3 {
    eye: Vec3::new(0.0, 0.0, 1.0),
    target: Vec3::ZERO,
    fov_y: core::f32::consts::FRAC_PI_2,
    ..trino_core::render3d::Camera3::DEFAULT
};

/// One frame of the `liquid` step, for a caller that reads it back itself.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn liquid_frame(renderer: &mut dyn Renderer) -> Result<(), &'static str> {
    use trino_core::lit::{Ambient, LinearLight};
    use trino_core::{DynVertex, DynamicMesh, LiquidSurface, Shading};
    let caps = *renderer.caps();
    if !caps.surface_layers {
        let none = renderer.liquid(&liquid_of(0)).is_none();
        return none.then_some(()).ok_or("liquid: an id without the caps");
    }
    renderer.begin_frame(Color::BLACK);
    if !renderer.begin_target(&LIQUID_MASK, Color::BLACK) {
        return Err("liquid: no target for the mask");
    }
    for i in 0..16 {
        let (x, y) = (i % 4, i / 4);
        let at = Rect::new(x as f32 * 16.0, y as f32 * 16.0, 16.0, 16.0);
        renderer.fill_rect(at, liquid_cell(x, y));
    }
    renderer.end_target();
    renderer.set_camera(&LIQUID_CAMERA);
    renderer.set_water(LIQUID_TIME, &[]);
    // White light from everywhere: the picture is the liquid's own colors.
    renderer.set_linear_light(Some(&LinearLight {
        sun: Vec3::ZERO,
        ambient: Ambient::Flat(Vec3::ONE),
        ..LinearLight::DEFAULT
    }));
    for (i, (x, paint)) in LIQUID_PIECES.into_iter().enumerate() {
        let corner = |u: f32, v: f32| DynVertex {
            uv: Vec2::new(u, v),
            ..DynVertex::new(
                Vec3::new(
                    x + (u * 2.0 - 1.0) * LIQUID_HALF.x,
                    (1.0 - v * 2.0) * LIQUID_HALF.y,
                    0.0,
                ),
                Vec3::new(0.0, 0.0, 1.0),
                Color::rgba(paint[0], paint[1], paint[2], paint[3]),
            )
        };
        let vertices = [
            corner(0.0, 0.0),
            corner(1.0, 0.0),
            corner(1.0, 1.0),
            corner(0.0, 1.0),
        ];
        let base = ModelParams {
            shading: if i == 2 {
                Shading::Gouraud
            } else {
                Shading::Unlit
            },
            ..ModelParams::DEFAULT
        };
        let params = LiquidSurface {
            liquid: liquid_of(i),
            tint: Color::WHITE,
            emissive: Color::BLACK,
        }
        .over(renderer, &base);
        // Either winding faces the camera: the pieces are flat.
        for indices in [[0, 2, 1, 0, 3, 2], [0, 1, 2, 0, 2, 3]] {
            let mesh = DynamicMesh {
                uvs: true,
                ..DynamicMesh::new(&vertices, &indices)
            };
            renderer.draw_mesh(&mesh, &trino_core::Mat34::IDENTITY, &params);
        }
    }
    renderer.end_frame();
    renderer.set_linear_light(None);
    Ok(())
}

/// The pixels of a [`liquid_frame`] drawn at `size`, `read` giving one:
/// `Ok(false)` where it can't, or the target draws no liquid.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn check_liquid(
    caps: &trino_core::Caps,
    size: (u32, u32),
    mut read: impl FnMut(u32, u32) -> Option<Color>,
) -> Result<bool, &'static str> {
    use trino_core::layers::Texel;
    use trino_core::liquid::LiquidVertex;
    if !caps.surface_layers {
        return Ok(false);
    }
    let (w, h) = (size.0 as f32, size.1 as f32);
    let view = LIQUID_CAMERA.view();
    let across = |i: usize| Vec3::new(view.m[i][0], view.m[i][1], view.m[i][2]);
    for (i, (x, paint)) in LIQUID_PIECES.into_iter().enumerate() {
        let l = liquid_of(i).quantized();
        let clock = l.clock(LIQUID_TIME);
        let v = if l.painted {
            LiquidVertex::of(paint.map(|c| c as f32 / 255.0))
        } else {
            LiquidVertex::PLAIN
        };
        let mut probed = 0;
        for k in 0..1600 {
            let u = Vec2::new(
                (k % 40) as f32 / 40.0 + 0.0125,
                (k / 40) as f32 / 40.0 + 0.0125,
            );
            let world = Vec3::new(
                x + (u.x * 2.0 - 1.0) * LIQUID_HALF.x,
                (1.0 - u.y * 2.0) * LIQUID_HALF.y,
                0.0,
            ) - LIQUID_CAMERA.eye;
            let depth = world.dot(across(2));
            let px = (w * 0.5 + world.dot(across(0)) / depth * h * 0.5) as u32;
            let py = (h * 0.5 - world.dot(across(1)) / depth * h * 0.5) as u32;
            let at = l.coords(&clock, u, &v);
            // Only where every read is well inside a cell, so that no filter
            // and no rounding matters.
            let inside = |c: f32| (0.1..0.9).contains(&(c * 4.0 - (c * 4.0).floor()));
            if !at.iter().all(|c| inside(c.x) && inside(c.y)) {
                continue;
            }
            let texels = at.map(|c| {
                let c = liquid_cell((c.x * 4.0).floor() as i32, (c.y * 4.0).floor() as i32);
                let f = |c: u8| c as f32 / 255.0;
                Texel::new(f(c.r), f(c.g), f(c.b), 1.0)
            });
            let c = l.color(&l.mix(&texels, &v), i == 2);
            let want = if i == 2 {
                trino_core::lit::display(Vec3::new(c[0], c[1], c[2]))
            } else {
                let b = |c: f32| (c * 255.0 + 0.5) as u8;
                Color::rgb(b(c[0]), b(c[1]), b(c[2]))
            };
            let Some(got) = read(px, py) else {
                return Ok(false);
            };
            let close = |a: u8, b: u8| a.abs_diff(b) <= 3;
            if !(close(got.r, want.r) && close(got.g, want.g) && close(got.b, want.b)) {
                return Err(match i {
                    0 => "liquid: wrong color (the calm piece)",
                    1 => "liquid: wrong color (the painted piece)",
                    _ => "liquid: wrong color (in linear light)",
                });
            }
            probed += 1;
        }
        if probed < 8 {
            return Err("liquid: too few points to probe");
        }
    }
    Ok(true)
}

/// Glyph access, `set_scissor` and `draw_triangles_2d`: a rectangle cut on
/// the right, above and below, a triangle, a bilinear sprite and a turned card
/// drawn with each filter, where the target has them; the whole rectangle and
/// no triangle where its caps refuse them.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn draw_2d(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    let mut glyphs = 0;
    renderer.text_glyphs(FONT, Vec2::ZERO, "ab c", &TextParams::DEFAULT, &mut |_| {
        glyphs += 1
    });
    if glyphs != if caps.text_effects { 3 } else { 0 } {
        return Err("draw 2d: text_glyphs does not match the caps");
    }
    for _ in 0..3 {
        draw_2d_frame(renderer)?;
    }
    let size = (caps.screen_width.into(), caps.screen_height.into());
    check_draw_2d(&caps, size, |x, y| renderer.read_pixel(x, y))
}

/// The turned cards of the `draw 2d` step (issue #249): 10 x 10 white texels
/// inside a ring of black ones, the background's color (a render target has
/// no alpha), `scale` pixels a texel; the bilinear one's corner first, the
/// nearest one's second.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
fn turned_cards(w: f32, h: f32) -> (f32, [Vec2; 2]) {
    let scale = (w * 0.008).min(h * 0.012);
    (
        scale,
        [Vec2::new(w * 0.05, h * 0.55), Vec2::new(w * 0.85, h * 0.45)],
    )
}

/// The cards' turn: their left edge moves this many pixels a row.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const CARD_TURN: f32 = 0.07;

/// One frame of the `draw 2d` step, for a caller that reads it back itself
/// (a browser can't wait for the GPU in place).
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn draw_2d_frame(renderer: &mut dyn Renderer) -> Result<(), &'static str> {
    use trino_core::{GlyphPose, TextFx, Vertex2d};
    let caps = *renderer.caps();
    let (w, h) = (caps.screen_width as f32, caps.screen_height as f32);
    let green = Color::rgb(0, 255, 0);
    let corner = |x: f32, y: f32| Vertex2d::new(Vec2::new(w * x, h * y), green);
    renderer.begin_frame(Color::BLACK);
    // An atlas for `SpriteParams::filter`: red and blue halves between greens.
    let atlas = trino_core::RenderTarget::new("targets/selftest-atlas", 16, 4);
    let card = trino_core::RenderTarget::new("targets/selftest-card", 12, 12);
    if caps.sprite_filter {
        if !renderer.begin_target(&atlas, green) {
            return Err("draw 2d: no target for the sprite filter's atlas");
        }
        renderer.fill_rect(Rect::new(4.0, 0.0, 4.0, 4.0), Color::rgb(255, 0, 0));
        renderer.fill_rect(Rect::new(8.0, 0.0, 4.0, 4.0), Color::rgb(0, 0, 255));
        renderer.end_target();
        if !renderer.begin_target(&card, Color::BLACK) {
            return Err("draw 2d: no target for the turned cards");
        }
        renderer.fill_rect(Rect::new(1.0, 1.0, 10.0, 10.0), Color::WHITE);
        renderer.end_target();
    }
    // Off center in Y, so a scissor applied upside down misses.
    renderer.set_scissor(Some(Rect::new(0.0, h * 0.3, w * 0.5, h * 0.15)));
    if renderer.scissor().is_some() != caps.scissor {
        return Err("draw 2d: the scissor does not match the caps");
    }
    renderer.fill_rect(
        Rect::new(w * 0.25, h * 0.25, w * 0.5, h * 0.25),
        Color::rgb(255, 0, 0),
    );
    renderer.set_scissor(None);
    renderer.draw_triangles_2d(
        None,
        &[corner(0.25, 0.6), corner(0.75, 0.6), corner(0.25, 0.9)],
    );
    renderer.draw_text_fx(
        FONT,
        Vec2::new(w * 0.6, h * 0.8),
        "tilt",
        &TextParams::DEFAULT,
        &TextFx::DEFAULT,
        &mut |_| GlyphPose {
            rotation: 0.1,
            ..GlyphPose::IDENTITY
        },
    );
    if caps.sprite_filter {
        renderer.draw_sprite(
            atlas.sprite,
            Vec2::new(w * 0.1, h * 0.05),
            &SpriteParams {
                region: Some(Rect::new(4.0, 0.0, 8.0, 4.0)),
                scale: Vec2::new(w * 0.1, h * 0.04),
                filter: trino_core::TexFilter::Bilinear,
                ..SpriteParams::DEFAULT
            },
        );
        let (scale, corners) = turned_cards(w, h);
        for (at, filter) in corners.into_iter().zip([
            trino_core::TexFilter::Bilinear,
            trino_core::TexFilter::Default,
        ]) {
            renderer.draw_sprite(
                card.sprite,
                at,
                &SpriteParams {
                    scale: Vec2::new(scale, scale),
                    rotation: CARD_TURN,
                    filter,
                    ..SpriteParams::DEFAULT
                },
            );
        }
    }
    renderer.end_frame();
    Ok(())
}

/// The pixels of a [`draw_2d_frame`] drawn at `size`, `read` giving one:
/// `Ok(false)` where it can't.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn check_draw_2d(
    caps: &trino_core::Caps,
    size: (u32, u32),
    mut read: impl FnMut(u32, u32) -> Option<Color>,
) -> Result<bool, &'static str> {
    let (w, h) = (size.0 as f32, size.1 as f32);
    let black = [0, 0, 0];
    let past = if caps.scissor { black } else { [255, 0, 0] };
    let inside = if caps.triangles_2d {
        [0, 255, 0]
    } else {
        black
    };
    for ((x, y), want) in [
        ((0.35, 0.37), [255, 0, 0]),
        ((0.65, 0.37), past),
        ((0.35, 0.27), past),
        ((0.35, 0.48), past),
        ((0.35, 0.68), inside),
    ] {
        let Some(got) = read((w * x) as u32, (h * y) as u32) else {
            return Ok(false);
        };
        let close = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 40;
        if !(close(got.r, want[0]) && close(got.g, want[1]) && close(got.b, want[2])) {
            return Err("draw 2d: wrong color (scissor or triangle)");
        }
    }
    // The bilinear sprite: its region's own colors up to both ends, no green
    // of the texels beside it, and the two mixed where they meet.
    if caps.sprite_filter {
        for (x, want) in [
            (0.102, [255, 0, 0]),
            (0.5, [128, 0, 128]),
            (0.898, [0, 0, 255]),
        ] {
            let Some(got) = read((w * x) as u32, (h * 0.13) as u32) else {
                return Ok(false);
            };
            let close = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 24;
            if !(close(got.r, want[0]) && got.g <= 2 && close(got.b, want[2])) {
                return Err("draw 2d: wrong color (the bilinear sprite)");
            }
        }
        // The turned cards' left edge, over rows enough for it to move a
        // whole pixel: by the slope a row with `Bilinear`, in one step with
        // `Default`. Where it is in a row comes from the light across it.
        const ROWS: u32 = 18;
        let (scale, corners) = turned_cards(w, h);
        for (at, smooth) in corners.into_iter().zip([true, false]) {
            let center = at + Vec2::new(6.0, 6.0) * scale;
            let edge = center.x - 5.0 * scale;
            let reach = scale * 0.5 + 3.0;
            let (from, to) = ((edge - reach) as u32, (edge + reach) as u32);
            let (mut last, mut widest, mut moved) = (None, 0.0f32, 0.0f32);
            let (mut black, mut white, mut between) = (0, 0, 0);
            for row in 0..ROWS {
                let y = center.y as u32 - ROWS / 2 + row;
                let mut light = 0.0;
                for x in from..to {
                    let Some(got) = read(x, y) else {
                        return Ok(false);
                    };
                    match got.g {
                        0..=7 => black += 1,
                        248..=255 => white += 1,
                        _ => between += 1,
                    }
                    light += got.g as f32 / 255.0;
                }
                if let Some(last) = last.replace(light) {
                    widest = widest.max((light - last).abs());
                    moved += light - last;
                }
            }
            if black < ROWS || white < ROWS {
                return Err("draw 2d: no edge where the turned card's is");
            }
            if (moved - CARD_TURN * (ROWS - 1) as f32).abs() > 0.9 || moved < 0.8 {
                return Err("draw 2d: the card is not turned");
            }
            if smooth && (between < ROWS || widest > 0.3) {
                return Err("draw 2d: the bilinear card's edge moves in steps");
            }
            if !smooth && (between > 0 || widest < 0.99) {
                return Err("draw 2d: the nearest card's edge is not a hard one");
            }
        }
    }
    Ok(true)
}

/// The `stereo` step's probed line (no allocation: a fixed buffer).
fn alloc_free_line(gpu_draws: u32) -> TextBuf<80> {
    let mut b = TextBuf::<80>::new();
    let _ = core::fmt::Write::write_fmt(
        &mut b,
        format_args!("TRINO_STEP:stereo probed both eyes and mono gpu_draws={gpu_draws}\n"),
    );
    b
}

/// What the `stereo` step could check.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StereoProbe {
    /// Both eyes and the mono frame read back and checked; `gpu_draws`:
    /// the stereo frame's draws on the hardware T&L path (the 3DS's
    /// PICA200, both eyes).
    Eyes { gpu_draws: u32 },
    /// A target without a stereo screen: one picture, the mono one.
    Mono,
    /// No pixel read-back here; only the counters were checked.
    Skipped,
}

/// The stereo scene's separation and convergence (world units).
pub const STEREO_SEPARATION: f32 = 0.4;
pub const STEREO_CONVERGENCE: f32 = 4.0;

/// Stereoscopic 3D (issue #63): the top screen once per eye, the 3D through
/// an off-axis projection, the 2D floated by its layer depth.
///
/// One frame with three things in it: a cyan square at the convergence
/// depth (zero parallax: the same pixels in both eyes), a magenta square
/// nearer (crossed parallax: the left eye's copy right of the right eye's,
/// by the closed form's amount), and a yellow HUD rectangle at
/// `LayerDepth(16)` (8 px apart each way). The slider is fixed at 1
/// ([`StereoSettings::with_slider`]), so the step never depends on the
/// console's slider. Then the same frame with the slider at 0: one picture,
/// the mono one, and no right eye. Where both eyes read back (the 3DS, the
/// PC's 3DS profile) every probe is checked; on a target without a stereo
/// screen the picture must be the mono one ([`StereoProbe::Mono`]).
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn stereo(renderer: &mut dyn Renderer) -> Result<StereoProbe, &'static str> {
    use trino_core::stereo::{Eye, LayerDepth, StereoMono, StereoSettings, project_eye};
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -STEREO_CONVERGENCE),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let flat = |c: Color| ModelParams {
        shading: Shading::Unlit,
        tint: c,
        emissive: c,
        ..ModelParams::DEFAULT
    };
    let (cyan, magenta, yellow) = (
        Color::rgba(0, 255, 255, 255),
        Color::rgba(255, 0, 255, 255),
        Color::rgba(255, 255, 0, 255),
    );
    // Squares facing the camera: (center x, view depth, half size, color).
    let far = (-0.9f32, STEREO_CONVERGENCE, 0.5f32, cyan);
    let near = (0.55f32, 2.0f32, 0.3f32, magenta);
    let hud = Rect::new(screen.x * 0.75, 12.0, 40.0, 16.0);
    let settings = StereoSettings::new(STEREO_SEPARATION, STEREO_CONVERGENCE);
    let draw = |r: &mut dyn Renderer, slider: f32| {
        // Several identical frames: the 3DS LCD is double-buffered.
        for _ in 0..3 {
            r.begin_frame(Color::BLACK);
            r.set_stereo(Some(&settings.with_slider(slider)));
            r.set_camera(&camera);
            r.set_light(&DEFAULT_LIGHT);
            for (x, z, half, c) in [far, near] {
                r.draw_model(
                    BLOCK,
                    &Transform3 {
                        position: Vec3::new(x, 0.0, z - STEREO_CONVERGENCE),
                        rotation: Vec3::ZERO,
                        scale: Vec3::new(half * 2.0, half * 2.0, 0.02),
                    },
                    Material::VertexLit,
                    &flat(c),
                );
            }
            r.set_layer_depth(LayerDepth(16));
            r.fill_rect(hud, yellow);
            r.set_layer_depth(LayerDepth::SCREEN);
            if r.stereo_eye() != Eye::Mono {
                return Err("stereo: game code saw an eye (draws are replayed per eye)");
            }
            r.end_frame();
        }
        Ok(r.stats().stereo)
    };
    let stats = draw(renderer, 1.0)?;
    let gpu_draws = renderer.stats().tnl.gpu_draws;
    let two = stats.eyes == 2;
    if caps.stereo != two {
        return Err("stereo: Caps::stereo and the eyes drawn disagree");
    }
    // Where a square's edges land in one eye (front face, z - 0.01).
    let ctx = trino_core::TnlContext::new(&camera, &DEFAULT_LIGHT, screen);
    let shift = |eye: Eye| eye.sign() * STEREO_SEPARATION * 0.5;
    let edges = |sq: (f32, f32, f32, Color), eye: Eye| {
        let z = sq.1 - 0.01;
        let x0 = project_eye(
            Vec3::new(sq.0 - sq.2, 0.0, z),
            ctx.focal(),
            ctx.center(),
            shift(eye),
            STEREO_CONVERGENCE,
        )
        .x;
        let x1 = project_eye(
            Vec3::new(sq.0 + sq.2, 0.0, z),
            ctx.focal(),
            ctx.center(),
            shift(eye),
            STEREO_CONVERGENCE,
        )
        .x;
        (x0, x1)
    };
    let cy = (screen.y * 0.5) as u32;
    let close = |a: Color, b: Color| {
        let d = |x: u8, y: u8| (x as i32 - y as i32).abs() <= 60;
        d(a.r, b.r) && d(a.g, b.g) && d(a.b, b.b)
    };
    // (eye, x, y, want)
    let mut probes: [(Eye, f32, u32, Color); 10] = [(Eye::Mono, 0.0, 0, Color::BLACK); 10];
    let hy = (hud.pos.y + hud.size.y * 0.5) as u32;
    if two {
        let (fl, fr) = edges(far, Eye::Left);
        let (nl0, nl1) = edges(near, Eye::Left);
        let (nr0, nr1) = edges(near, Eye::Right);
        let want = trino_core::stereo::parallax_px(
            near.1 - 0.01,
            STEREO_SEPARATION,
            ctx.focal(),
            STEREO_CONVERGENCE,
        );
        if !(want < -8.0 && ((nr0 - nl0) - want).abs() < 0.5) {
            return Err("stereo: the near square's parallax is not the closed form's");
        }
        let (h0, h1) = (hud.pos.x, hud.pos.x + hud.size.x);
        probes = [
            // Zero parallax: the far square's edges in both eyes.
            (Eye::Left, fl + 3.0, cy, cyan),
            (Eye::Right, fl + 3.0, cy, cyan),
            (Eye::Left, fr + 3.0, cy, Color::BLACK),
            (Eye::Right, fr + 3.0, cy, Color::BLACK),
            // Crossed: inside the right eye's copy, left of the left one's.
            (Eye::Right, nr0 + 3.0, cy, magenta),
            (Eye::Left, nr0 + 3.0, cy, Color::BLACK),
            (Eye::Left, nl1 - 3.0, cy, magenta),
            (Eye::Right, nl1 - 3.0, cy, Color::BLACK),
            // The HUD: the left eye's 8 px right, the right eye's 8 px left.
            (Eye::Right, h0 - 4.0, hy, yellow),
            (Eye::Left, h1 + 4.0, hy, yellow),
        ];
        let _ = nr1;
    }
    let mut read = 0;
    for (eye, x, y, want) in probes.iter().filter(|_| two) {
        let Some(got) = renderer.read_eye_pixel(*eye, *x as u32, *y) else {
            break;
        };
        read += 1;
        if !close(got, *want) {
            return Err(match (eye, *want == Color::BLACK) {
                (Eye::Left, false) => "stereo: the left eye is missing a shape it should show",
                (Eye::Left, true) => "stereo: the left eye shows a shape where it shouldn't",
                (_, false) => "stereo: the right eye is missing a shape it should show",
                (_, true) => "stereo: the right eye shows a shape where it shouldn't",
            });
        }
    }
    // The slider at 0: one picture, the mono one, no extra eye.
    let mono = draw(renderer, 0.0)?;
    if mono.eyes > 1 || (caps.stereo && mono.mono != StereoMono::Slider) {
        return Err("stereo: the slider at 0 still drew two eyes");
    }
    if renderer.read_eye_pixel(Eye::Right, 0, 0).is_some() {
        return Err("stereo: a mono frame has a right eye");
    }
    let (ml0, ml1) = edges(near, Eye::Mono);
    let (fm0, _) = edges(far, Eye::Mono);
    let mono_probes = [
        (ml0 + 3.0, cy, magenta),
        (ml0 - 3.0, cy, Color::BLACK),
        (ml1 - 3.0, cy, magenta),
        (ml1 + 3.0, cy, Color::BLACK),
        (fm0 + 3.0, cy, cyan),
        (hud.pos.x + 3.0, hy, yellow),
        (hud.pos.x - 3.0, hy, Color::BLACK),
    ];
    for (x, y, want) in mono_probes {
        let Some(got) = renderer.read_eye_pixel(Eye::Mono, x as u32, y) else {
            return Ok(StereoProbe::Skipped);
        };
        if !close(got, want) {
            return Err("stereo: the mono frame is not the mono picture");
        }
    }
    Ok(match (two, read) {
        (true, 10) => StereoProbe::Eyes { gpu_draws },
        (true, _) => StereoProbe::Skipped,
        (false, _) => StereoProbe::Mono,
    })
}

/// Two screens: `Renderer::on_screen` / `screen_size` /
/// `read_screen_pixel` and touch routing (`InputState::pointer_on`).
///
/// - A bottom-screen pointer is never reported to top-screen picking.
/// - With a second screen (3DS, the PC's 3DS profile): a strip on each
///   screen and the quadrant card in 3D on the bottom, then both screens
///   read back. The card's quadrants are probed where the *bottom's*
///   320x240 projection puts them (a top-screen projection leaking through
///   misses them), the top keeps its clear color where the card would land
///   there, and neither strip shows on the other screen (no missing or
///   shared framebuffer). Going back to the top after the bottom must be
///   refused.
/// - With one screen (N64, PC native): `on_screen(Bottom)` says no and
///   draws stay on the top: `Ok(false)`, also where read-back is missing.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn dual_screen(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let mut touch = InputState::default();
    touch.pointer = Some(Vec2::new(40.0, 30.0));
    touch.pointer_screen = Screen::Bottom.index();
    if touch.pointer_on(Screen::Top).is_some() {
        return Err("dual screen: a bottom-screen touch reached top-screen picking");
    }
    if touch.pointer_on(Screen::Bottom) != Some(Vec2::new(40.0, 30.0)) {
        return Err("dual screen: a bottom-screen touch is missing on the bottom");
    }
    let top = renderer
        .screen_size(Screen::Top)
        .ok_or("dual screen: no top screen")?;
    // The N64 has one screen in every build: the constant leaves the two-screen
    // probes out of its ROM.
    let second = renderer
        .screen_size(Screen::Bottom)
        .filter(|_| cfg!(not(target_os = "none")));
    let Some(bottom) = second else {
        renderer.begin_frame(Color::BLACK);
        let refused = !renderer.on_screen(Screen::Bottom);
        let stayed = renderer.screen() == Screen::Top && renderer.on_screen(Screen::Top);
        renderer.end_frame();
        if !(refused && stayed) {
            return Err("dual screen: a single-screen target left the top screen");
        }
        return Ok(false);
    };
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -1.2),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let unlit = ModelParams {
        shading: Shading::Unlit,
        ..ModelParams::DEFAULT
    };
    let clear = [0, 0, 120];
    let (yellow, cyan) = (Color::rgb(255, 255, 0), Color::rgb(0, 255, 255));
    // Several identical frames: the 3DS LCDs are double-buffered.
    for _ in 0..3 {
        renderer.begin_frame(Color::rgb(clear[0], clear[1], clear[2]));
        if !renderer.on_screen(Screen::Top) {
            return Err("dual screen: on_screen(Top) refused at the frame's start");
        }
        renderer.fill_rect(Rect::new(0.0, 0.0, top.x, 16.0), yellow);
        if !renderer.on_screen(Screen::Bottom) {
            return Err("dual screen: on_screen(Bottom) refused with a second screen");
        }
        renderer.set_camera(&camera);
        renderer.set_light(&DEFAULT_LIGHT);
        renderer.draw_model(CARD, &Transform3::default(), Material::VertexLit, &unlit);
        renderer.fill_rect(Rect::new(0.0, bottom.y - 16.0, bottom.x, 16.0), cyan);
        if renderer.on_screen(Screen::Top) || renderer.screen() != Screen::Bottom {
            return Err("dual screen: went back to the top after the bottom");
        }
        renderer.end_frame();
    }
    let close = |c: Color, want: [u8; 3], tol: i32| {
        (c.r as i32 - want[0] as i32).abs() <= tol
            && (c.g as i32 - want[1] as i32).abs() <= tol
            && (c.b as i32 - want[2] as i32).abs() <= tol
    };
    let Some(strip) = renderer.read_screen_pixel(Screen::Top, 8, 8) else {
        return Ok(false); // backend cannot read back
    };
    if !close(strip, [255, 255, 0], 40) {
        return Err("dual screen: the top strip is missing");
    }
    let mid = renderer.read_screen_pixel(Screen::Top, top.x as u32 / 2, top.y as u32 / 2);
    if !mid.is_some_and(|c| close(c, clear, 40)) {
        return Err("dual screen: bottom-screen 3D landed on the top screen");
    }
    let low = renderer.read_screen_pixel(Screen::Top, 8, top.y as u32 - 8);
    if !low.is_some_and(|c| close(c, clear, 40)) {
        return Err("dual screen: the bottom strip landed on the top screen");
    }
    let at = |r: &mut dyn Renderer, x: f32, y: f32| {
        r.read_screen_pixel(Screen::Bottom, x as u32, y as u32)
    };
    if !at(renderer, 8.0, bottom.y - 8.0).is_some_and(|c| close(c, [0, 255, 255], 40)) {
        return Err("dual screen: the bottom strip is missing (no bottom framebuffer?)");
    }
    if at(renderer, 8.0, 8.0).is_none_or(|c| close(c, [255, 255, 0], 80)) {
        return Err("dual screen: the top strip landed on the bottom screen");
    }
    // The card through the bottom's projection: near its corners and just
    // outside its left and right edges. A 400-wide projection shifts the
    // card 40 px right, enough to move both kinds of probe.
    let view = camera.view();
    let half = camera.fov_y * 0.5;
    let focal = cos(half) / sin(half) * bottom.y * 0.5;
    let project = |world: Vec3| {
        let v = view.transform_point(world);
        (
            bottom.x * 0.5 + v.x * focal / v.z,
            bottom.y * 0.5 - v.y * focal / v.z,
        )
    };
    let corners = [
        (Vec3::new(-0.35, 0.35, -0.05), [255, 0, 0]),
        (Vec3::new(0.35, 0.35, -0.05), [0, 255, 0]),
        (Vec3::new(-0.35, -0.35, -0.05), [0, 0, 255]),
        (Vec3::new(0.35, -0.35, -0.05), [255, 255, 255]),
    ];
    for (world, want) in corners {
        let (x, y) = project(world);
        if !at(renderer, x, y).is_some_and(|c| close(c, want, 48)) {
            return Err("dual screen: wrong color in the bottom screen's 3D card");
        }
    }
    for side in [-0.7, 0.7] {
        let (x, y) = project(Vec3::new(side, 0.0, -0.05));
        if !at(renderer, x, y).is_some_and(|c| c.r < 60 && c.g < 60 && c.b < 60) {
            return Err("dual screen: the bottom screen's 3D card is off its projection");
        }
    }
    Ok(true)
}

/// Unit block (1x1x1, centered) used by [`occlusion`].
const BLOCK: ModelId = ModelId::from_path("models/c64_block_stone");

/// Depth occlusion: boxes standing on a large floor, seen from a
/// third-person camera — castle64's player and boars on the ground. Probes
/// each box's front face just above the floor: it must show the box, never
/// the floor. A backend that resolves depth per triangle instead of per
/// pixel paints big floor triangles over whatever stands on them (the
/// original 3DS path: citro2d's one averaged depth per triangle). The PC
/// and N64 z-buffers pass trivially; the check exists so no backend can
/// regress to per-triangle depth. `Ok(false)` where `read_pixel` is
/// unsupported.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn occlusion(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 2.6, -6.0),
        target: Vec3::new(0.0, 0.4, 0.0),
        ..Camera3::default()
    };
    // Flat colors whatever the block's vertex colors: tint black for the
    // floor; the boxes' tint zeroes green and the emissive saturates red
    // and blue — pure magenta.
    let floor = ModelParams {
        shading: Shading::Unlit,
        tint: Color::rgba(0, 0, 0, 255),
        ..ModelParams::DEFAULT
    };
    let boxes = ModelParams {
        shading: Shading::Unlit,
        tint: Color::rgba(255, 0, 255, 255),
        emissive: Color::rgba(255, 0, 255, 255),
        ..ModelParams::DEFAULT
    };
    let spots = [
        Vec3::new(-2.2, 0.5, -1.0),
        Vec3::new(0.0, 0.5, 0.0),
        Vec3::new(2.0, 0.5, 2.5),
        Vec3::new(-1.0, 0.5, 5.0),
    ];
    // Several identical frames: the 3DS LCD is double-buffered.
    for _ in 0..3 {
        renderer.begin_frame(Color::rgba(40, 60, 200, 255));
        renderer.set_camera(&camera);
        renderer.set_light(&DEFAULT_LIGHT);
        renderer.draw_model(
            BLOCK,
            &Transform3 {
                position: Vec3::new(0.0, -0.5, 4.0),
                rotation: Vec3::ZERO,
                scale: Vec3::new(30.0, 1.0, 30.0),
            },
            Material::VertexLit,
            &floor,
        );
        for at in spots {
            let t = Transform3 {
                position: at,
                ..Transform3::default()
            };
            renderer.draw_model(BLOCK, &t, Material::VertexLit, &boxes);
        }
        renderer.end_frame();
    }
    let view = camera.view();
    let half = camera.fov_y * 0.5;
    let focal = cos(half) / sin(half) * screen.y * 0.5;
    let pixel = |renderer: &mut dyn Renderer, world: Vec3| {
        let v = view.transform_point(world);
        let x = screen.x * 0.5 + v.x * focal / v.z;
        let y = screen.y * 0.5 - v.y * focal / v.z;
        renderer.read_pixel(x as u32, y as u32)
    };
    // The floor itself rendered (in front of the first box).
    let Some(f) = pixel(renderer, Vec3::new(0.0, 0.0, -2.0)) else {
        return Ok(false); // backend cannot read back
    };
    if f.r > 60 || f.g > 60 || f.b > 60 {
        return Err("occlusion: the floor did not render");
    }
    for at in spots {
        // Front face (z - 0.5), low: 0.08 and 0.25 above the floor.
        for (dx, h) in [(0.0, 0.08), (-0.25, 0.25), (0.25, 0.25)] {
            let p = Vec3::new(at.x + dx, h, at.z - 0.5);
            let Some(c) = pixel(renderer, p) else {
                return Ok(false);
            };
            if !(c.r > 150 && c.g < 100 && c.b > 150) {
                return Err("occlusion: the floor painted over a box standing on it");
            }
        }
    }
    Ok(true)
}

/// Bitmap text: the font's glyph table loaded (metrics) and drawing emits
/// one sprite per visible glyph (the atlas + sprite regions work).
pub fn text(renderer: &mut dyn Renderer) -> Result<(), &'static str> {
    // trino5x7: 'x' and '0' are 5 px wide + 1 px spacing; cells are 10 tall.
    if renderer.measure_text(FONT, "x00", 1.0) != Vec2::new(18.0, 10.0) {
        return Err("font metrics (glyph table missing or wrong)");
    }
    renderer.begin_frame(Color::BLACK);
    renderer.draw_text(FONT, Vec2::new(4.0, 4.0), "TRINO 64", &TextParams::DEFAULT);
    renderer.end_frame();
    // 7 glyphs: the space advances without drawing.
    if renderer.stats().sprites != 7 {
        return Err("draw_text glyph count");
    }
    Ok(())
}

/// Data blobs arrive byte-for-byte.
pub fn blob(platform: &mut dyn Platform) -> Result<(), &'static str> {
    match platform.blob(BLOB) {
        Some(bytes) if bytes == BLOB_CONTENT => Ok(()),
        Some(_) => Err("blob content mismatch"),
        None => Err("blob missing"),
    }
}

/// The localized font (`[fonts.i18n]`: `chars = "auto"`, one atlas per
/// language).
pub const I18N_FONT: FontId = FontId::from_path("fonts/i18n");

/// Localization (issue #59) end to end: every baked language loads from
/// `i18n/languages`, the system language picks one, and in each of en-US,
/// pt-BR and es-ES a key, its fallback, a plural and a price come out in
/// the language's words and number format, drawn with the language's own
/// glyph-subset atlas. Pixels: the price's last glyph columns are lit and
/// the columns just past its measured width are dark, so the drawn text is
/// the language's (the three prices differ in width). `Ok(false)` where
/// `read_pixel` is unsupported (the logic still ran).
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn i18n(
    renderer: &mut dyn Renderer,
    platform: &mut dyn Platform,
) -> Result<bool, &'static str> {
    use trino_core::i18n::{Arg, LangId, Localizer, StrKey};
    const HELLO: StrKey = StrKey::new("selftest.hello");
    const PRICE: StrKey = StrKey::new("selftest.price");
    const COINS: StrKey = StrKey::new("selftest.coins");
    const ONLY_EN: StrKey = StrKey::new("selftest.only_en");
    let mut loc: Localizer<'static, 4> = Localizer::new();
    if loc.load(platform) < 3 {
        return Err("i18n: i18n/languages or a language's table is missing");
    }
    if loc.tag() != "en-US" {
        return Err("i18n: the default language is not loaded first");
    }
    // Whatever the system says, the pick is a loaded language.
    let system = platform.system_language();
    let picked = loc.pick(None, system);
    if loc.table(picked).is_none() {
        return Err("i18n: the system language's pick is not a loaded language");
    }
    let cases: [(&str, &str, &str, &str, &str, &str); 3] = [
        (
            "en-US",
            "Hello",
            "Price: $1,200.00",
            "1 coin",
            "0 coins",
            "fonts/i18n",
        ),
        (
            "pt-BR",
            "Olá",
            "Preço: R$ 1.200,00",
            "1 moeda",
            "0 moeda",
            "fonts/i18n@pt-BR",
        ),
        (
            "es-ES",
            "Hola",
            "Precio: 1200,00 €",
            "1 moneda",
            "0 monedas",
            "fonts/i18n@es-ES",
        ),
    ];
    let mut probed = true;
    let mut buf: TextBuf<48> = TextBuf::new();
    for (tag, hello, price, one, zero, atlas) in cases {
        if !loc.set_language(LangId::new(tag)) {
            return Err("i18n: a language did not load");
        }
        if loc.tr(HELLO) != hello {
            return Err("i18n: a key is not in the language's words");
        }
        if loc.tr(ONLY_EN) != "Fallback" {
            return Err("i18n: a missing key did not fall back to en-US");
        }
        if loc.tr_fmt(COINS, &[Arg::int("n", 1)], &mut buf) != one
            || loc.tr_fmt(COINS, &[Arg::int("n", 0)], &mut buf) != zero
        {
            return Err("i18n: a plural picked the wrong form");
        }
        let font = loc.font(I18N_FONT);
        if font != FontId::from_path(atlas) {
            return Err("i18n: the language does not draw with its own atlas");
        }
        let text = loc.tr_fmt(PRICE, &[Arg::money("amount", 120_000)], &mut buf);
        if text != price {
            return Err("i18n: a price is not in the language's number format");
        }
        let size = renderer.measure_text(font, text, 1.0);
        if size.x < 20.0 || size.y < 8.0 {
            return Err("i18n: the language's atlas is not loaded");
        }
        if renderer.measure_text(I18N_FONT, "Hello", 1.0).x < 10.0 {
            return Err("i18n: the default atlas is not loaded");
        }
        // Several identical frames: the 3DS LCDs are double-buffered.
        let at = Vec2::new(8.0, 8.0);
        for _ in 0..3 {
            renderer.begin_frame(Color::BLACK);
            renderer.draw_text(font, at, text, &TextParams::DEFAULT);
            renderer.end_frame();
        }
        let lit = |r: &mut dyn Renderer, x0: f32, x1: f32| -> Option<bool> {
            let mut any = false;
            let mut x = x0;
            while x < x1 {
                for y in (at.y as u32 + 1..(at.y + size.y) as u32).step_by(2) {
                    let c = r.read_pixel(x as u32, y)?;
                    any |= c.r as u16 + c.g as u16 + c.b as u16 > 240;
                }
                x += 1.0;
            }
            Some(any)
        };
        let end = at.x + size.x;
        let last = lit(renderer, end - 4.0, end);
        match (last, lit(renderer, end + 3.0, end + 14.0)) {
            (Some(true), Some(false)) => {}
            (Some(_), Some(_)) => {
                return Err("i18n: the drawn price does not end where its language's ends");
            }
            _ => probed = false,
        }
    }
    // Back to the language the system picked.
    loc.set_language(picked);
    Ok(probed)
}

/// `ui/selftest.ui.ron`, baked as a blob on every target (issue #58).
pub const UI_SCREEN: BlobId = BlobId::from_path("ui/selftest");

/// The UI system (issue #58) end to end: the baked `ui/selftest` screen
/// parses, lays out inside the target's safe area, draws its focused
/// button in the theme's focus color, moves the focus with the D-pad,
/// clicks with A, and a touch on the bottom screen (the main one where
/// there is one screen) taps the `touch` button. `Ok(false)` where
/// `read_pixel` is unsupported (the logic still ran).
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn ui_layout(
    renderer: &mut dyn Renderer,
    platform: &mut dyn Platform,
) -> Result<bool, &'static str> {
    use trino_core::ui::{Theme, Ui, UiEnv, UiScreen};
    let bytes = platform
        .blob(UI_SCREEN)
        .ok_or("ui layout: blob ui/selftest missing")?;
    let screen = UiScreen::parse(bytes).map_err(|_| "ui layout: ui/selftest does not parse")?;
    let mut ui: Ui<16> = Ui::new();
    let env = UiEnv::of(renderer);
    let idle = InputState::default();
    let frame = |r: &mut dyn Renderer, ui: &mut Ui<16>| {
        // Several identical frames: the 3DS LCDs are double-buffered.
        for _ in 0..3 {
            r.begin_frame(Color::BLACK);
            ui.draw(r, &screen, &env);
            r.end_frame();
        }
    };
    frame(renderer, &mut ui);
    let _ = ui.update(&screen, &idle, &idle, 0.0);
    if ui.focused(&screen).map(|f| f.0) != Some("one") {
        return Err("ui layout: the first button is not focused");
    }
    if ui.unreachable(&screen).is_some() {
        return Err("ui layout: the pad cannot reach every button");
    }
    // The stack sits inside the safe area, centered.
    let (_, one) = ui.rect_of(&screen, "one").ok_or("ui layout: no `one`")?;
    let top = renderer
        .screen_size(Screen::Top)
        .ok_or("ui layout: no screen")?;
    let safe = renderer.safe_area(Screen::Top);
    let mid = one.pos.x + one.size.x * 0.5;
    if (mid - top.x * 0.5).abs() > 1.0 || one.pos.y < safe.top as f32 {
        return Err("ui layout: the stack is not centered in the safe area");
    }
    // D-pad down: `two` takes the focus; A clicks it.
    let mut down = InputState::default();
    down.set(trino_core::Button::DpadDown, true);
    let _ = ui.update(&screen, &down, &idle, 1.0 / 60.0);
    let _ = ui.update(&screen, &idle, &down, 1.0 / 60.0);
    if ui.focused(&screen).map(|f| f.0) != Some("two") {
        return Err("ui layout: D-pad down did not move the focus to `two`");
    }
    let mut a = InputState::default();
    a.set(trino_core::Button::A, true);
    if ui.update(&screen, &a, &idle, 1.0 / 60.0).clicked() != Some("two") {
        return Err("ui layout: A did not click the focused button");
    }
    let _ = ui.update(&screen, &idle, &a, 1.0 / 60.0);
    frame(renderer, &mut ui);
    let (_, two) = ui.rect_of(&screen, "two").ok_or("ui layout: no `two`")?;
    let theme = Theme::DEFAULT;
    // Left of the centered label, inside the focus ring.
    let at = |r: Rect| {
        (
            (r.pos.x + r.size.x * 0.1) as u32,
            (r.pos.y + r.size.y * 0.5) as u32,
        )
    };
    let close = |c: Color, want: Color| {
        (c.r as i32 - want.r as i32).abs() <= 40
            && (c.g as i32 - want.g as i32).abs() <= 40
            && (c.b as i32 - want.b as i32).abs() <= 40
    };
    let (x, y) = at(two);
    let Some(focused) = renderer.read_screen_pixel(Screen::Top, x, y) else {
        return ui_touch(&screen, &mut ui).map(|_| false);
    };
    if !close(focused, theme.focus) {
        return Err("ui layout: the focused button is not in the focus color");
    }
    let (x, y) = at(one);
    if !renderer
        .read_screen_pixel(Screen::Top, x, y)
        .is_some_and(|c| close(c, theme.button))
    {
        return Err("ui layout: an unfocused button is not in the button color");
    }
    ui_touch(&screen, &mut ui)?;
    // The tap focused `touch`: probe it where it is drawn.
    frame(renderer, &mut ui);
    let (on, touch) = ui
        .rect_of(&screen, "touch")
        .ok_or("ui layout: no `touch`")?;
    let (x, y) = at(touch);
    if !renderer
        .read_screen_pixel(on, x, y)
        .is_some_and(|c| close(c, theme.focus))
    {
        return Err("ui layout: the tapped button is not focused on its screen");
    }
    Ok(true)
}

/// A tap (press, then the finger lifts with no position, as on the 3DS)
/// on the `touch` button's screen clicks it.
fn ui_touch(
    screen: &trino_core::ui::UiScreen<'_>,
    ui: &mut trino_core::ui::Ui<16>,
) -> Result<(), &'static str> {
    let (on, touch) = ui.rect_of(screen, "touch").ok_or("ui layout: no `touch`")?;
    let mut press = InputState::default();
    press.pointer = Some(Vec2::new(
        touch.pos.x + touch.size.x * 0.5,
        touch.pos.y + touch.size.y * 0.5,
    ));
    press.pointer_screen = on.index();
    press.set_pointer_button(trino_core::PointerButton::Primary, true);
    let _ = ui.update(screen, &press, &InputState::default(), 1.0 / 60.0);
    let lift = InputState::default();
    if ui.update(screen, &lift, &press, 1.0 / 60.0).clicked() != Some("touch") {
        return Err("ui layout: a tap did not click the touch button");
    }
    if ui.focused(screen).map(|f| f.0) != Some("touch") {
        return Err("ui layout: a tap did not focus the touch button");
    }
    Ok(())
}

/// Save data round-trips through the real medium (EEPROM / SD / file).
pub fn save(platform: &mut dyn Platform) -> Result<(), &'static str> {
    if platform.save_capacity() < 16 {
        return Err("no save medium");
    }
    let data = b"trino-save-v1";
    platform.save_write(data).map_err(|_| "save write")?;
    let mut back = [0u8; 32];
    let n = platform.save_read(&mut back).map_err(|_| "save read")?;
    if n != data.len() || &back[..n] != data {
        return Err("save read-back mismatch");
    }
    Ok(())
}

/// Saves survive damage (issue #68), through the real medium (the N64
/// EEPROM's A/B slots, the 3DS's SD slot files, the PC's files, the Web's
/// `localStorage` keys): bit rot in the newest save falls back to the one
/// before it and says so, a torn rewrite too, a save cut short by a power
/// cut leaves the previous one readable, a medium damaged everywhere reads
/// as no save and the next write repairs it, and versioned saves migrate.
/// Leaves an intact save behind.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn save_recovery(platform: &mut dyn Platform) -> Result<(), &'static str> {
    use trino_core::save;
    use trino_core::{SaveFault, SaveStatus};
    if platform.save_capacity() < 64 {
        return Err("save recovery: no save medium");
    }
    let mut buf = [0u8; 64];
    let read =
        |p: &mut dyn Platform, buf: &mut [u8; 64]| -> Result<(usize, SaveStatus), &'static str> {
            let n = p.save_read(buf).map_err(|_| "save recovery: read")?;
            Ok((n.min(64), p.save_status()))
        };
    let write =
        |p: &mut dyn Platform, d: &[u8]| p.save_write(d).map_err(|_| "save recovery: write");
    platform.log("TRINO_STEP:save recovery 1/7\n");
    // 1. Two saves: both slots hold one, the newest reads back.
    write(platform, b"recovery-1")?;
    write(platform, b"recovery-2")?;
    let (n, st) = read(platform, &mut buf)?;
    if &buf[..n] != b"recovery-2" || st != SaveStatus::Ok {
        return Err("save recovery: the newest save did not read back intact");
    }
    platform.log("TRINO_STEP:save recovery 2/7\n");
    // 2. Bit rot in the newest: the previous save, reported.
    platform
        .save_fault(SaveFault::FlipNewest)
        .map_err(|_| "save recovery: no fault hook")?;
    let (n, st) = read(platform, &mut buf)?;
    if &buf[..n] != b"recovery-1" || st != SaveStatus::RecoveredFromBackup {
        return Err("save recovery: a flipped bit did not fall back to the previous save");
    }
    platform.log("TRINO_STEP:save recovery 3/7\n");
    // 3. The next save replaces the damaged slot.
    write(platform, b"recovery-3")?;
    let (n, st) = read(platform, &mut buf)?;
    if &buf[..n] != b"recovery-3" || st != SaveStatus::Ok {
        return Err("save recovery: the save after a recovery did not read back");
    }
    platform.log("TRINO_STEP:save recovery 4/7\n");
    // 4. A save started and cut short (the N64 writes one EEPROM block a
    //    step; the files finish at once): the previous save or the new one,
    //    never a mix.
    platform
        .save_begin(b"recovery-4")
        .map_err(|_| "save recovery: begin")?;
    let _ = platform.save_step(0);
    let (n, st) = read(platform, &mut buf)?;
    if !(&buf[..n] == b"recovery-3" || &buf[..n] == b"recovery-4") || st != SaveStatus::Ok {
        return Err("save recovery: a save cut short broke the previous one");
    }
    platform.log("TRINO_STEP:save recovery 5/7\n");
    // 5. A rewrite torn in place: the save before it.
    write(platform, b"recovery-5")?;
    platform
        .save_fault(SaveFault::TearNewest)
        .map_err(|_| "save recovery: no fault hook")?;
    let (n, st) = read(platform, &mut buf)?;
    let prev = &buf[..n] == b"recovery-3" || &buf[..n] == b"recovery-4";
    if !prev || st != SaveStatus::RecoveredFromBackup {
        return Err("save recovery: a torn save did not fall back to the previous save");
    }
    platform.log("TRINO_STEP:save recovery 6/7\n");
    // 6. Damage everywhere: none of these saves (the 3DS and the PC may
    //    still hold a save from before slot files, reported as recovered),
    //    then a write repairs the medium.
    platform
        .save_fault(SaveFault::FlipAll)
        .map_err(|_| "save recovery: no fault hook")?;
    let (n, st) = read(platform, &mut buf)?;
    if buf[..n].starts_with(b"recovery-")
        || !matches!(st, SaveStatus::Corrupted | SaveStatus::RecoveredFromBackup)
    {
        return Err("save recovery: a medium damaged everywhere still read a save");
    }
    platform.log("TRINO_STEP:save recovery 7/7\n");
    // 7. Versioned saves: an older version migrates, a newer one is refused.
    let mut v = [0u8; 32];
    let k = save::write_versioned(1, b"coins=7", &mut v).ok_or("save recovery: version tag")?;
    write(platform, &v[..k])?;
    let mut migrate = |from: u16, d: &mut [u8], len: usize| {
        // Version 2 added a lives counter after the coins.
        (from == 1 && len + 8 <= d.len()).then(|| {
            d[len..len + 8].copy_from_slice(b";lives=3");
            len + 8
        })
    };
    let l = save::load_versioned(platform, &mut buf, 2, &mut migrate)
        .map_err(|_| "save recovery: load")?;
    if !l.migrated
        || l.from != 1
        || &buf[..l.len] != b"coins=7;lives=3"
        || l.status != SaveStatus::Ok
    {
        return Err("save recovery: a version 1 save did not migrate to version 2");
    }
    let k = save::write_versioned(9, b"future", &mut v).ok_or("save recovery: version tag")?;
    write(platform, &v[..k])?;
    let l = save::load_versioned(platform, &mut buf, 2, &mut migrate)
        .map_err(|_| "save recovery: load")?;
    if l.len != 0 || l.from != 9 {
        return Err("save recovery: a save from a newer version loaded");
    }
    // Leave an intact save behind (the next steps and runs read it).
    write(platform, b"trino-save-v1")?;
    let (n, st) = read(platform, &mut buf)?;
    if &buf[..n] != b"trino-save-v1" || st != SaveStatus::Ok {
        return Err("save recovery: the medium was not repaired");
    }
    Ok(())
}

/// The quadrant texture as a sprite (billboards sample regions of it).
pub const QUADRANTS: SpriteId = SpriteId::from_path("sprites/selftest_quadrants");

/// Billboards + particles: two camera-facing quads showing single texture
/// quadrants (a sprite region, clamped — no bleeding from the neighbour),
/// probed by pixel; then a particle burst must emit one billboard per
/// particle. `Ok(false)` where `read_pixel` is unsupported.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn billboards(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -4.0),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let quad = |region: Rect| BillboardParams {
        size: Vec2::new(1.2, 1.2),
        region: Some(region),
        ..BillboardParams::DEFAULT
    };
    let left = Vec3::new(-1.0, 0.0, 0.0);
    let right = Vec3::new(1.0, 0.0, 0.0);
    for _ in 0..3 {
        renderer.begin_frame(Color::BLACK);
        renderer.set_camera(&camera);
        renderer.set_light(&DEFAULT_LIGHT);
        // Top-left quadrant (red) on the left, bottom-right (white) right.
        renderer.draw_billboard(QUADRANTS, left, &quad(Rect::new(0.0, 0.0, 8.0, 8.0)));
        renderer.draw_billboard(QUADRANTS, right, &quad(Rect::new(8.0, 8.0, 8.0, 8.0)));
        renderer.end_frame();
    }
    let view = camera.view();
    let half = camera.fov_y * 0.5;
    let focal = cos(half) / sin(half) * screen.y * 0.5;
    let mut probed = true;
    for (world, want) in [(left, [255u8, 0, 0]), (right, [255, 255, 255])] {
        let v = view.transform_point(world);
        let x = screen.x * 0.5 + v.x * focal / v.z;
        let y = screen.y * 0.5 - v.y * focal / v.z;
        let Some(got) = renderer.read_pixel(x as u32, y as u32) else {
            probed = false;
            break;
        };
        let close = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 48;
        if !(close(got.r, want[0]) && close(got.g, want[1]) && close(got.b, want[2])) {
            return Err("billboard: wrong color (region or clamp broken)");
        }
    }
    // Particles: a burst of 12 draws 12 billboards (all in front of the
    // camera: a slow upward puff at the origin).
    let mut puff: ParticleSystem<16> = ParticleSystem::new(
        Emitter {
            sprite: QUADRANTS,
            rate: 0.0,
            life: (1.0, 1.0),
            speed: (0.1, 0.2),
            size: (0.3, 0.3),
            ..Emitter::DEFAULT
        },
        5,
    );
    puff.burst(12);
    puff.update(0.1);
    renderer.begin_frame(Color::BLACK);
    renderer.set_camera(&camera);
    puff.draw(renderer);
    renderer.end_frame();
    if renderer.stats().sprites != 12 {
        return Err("particles: expected one billboard per particle");
    }
    Ok(probed)
}

/// The looping water ambience (`[sounds.water]`, `loop = true`).
pub const WATER: trino_core::SoundId = trino_core::SoundId::from_path("sounds/water");
/// A stinger track (`[music.fanfare]`).
pub const FANFARE: trino_core::MusicId = trino_core::MusicId::from_path("music/fanfare");

/// The backend's input with nothing pressed (the emulator harnesses press
/// nothing): no button, key, right stick or trigger. On consoles this runs
/// the shims' reads (the N64's C-button bits, the 3DS's ZL/ZR and C-stick),
/// so a bit packed into the wrong place fails here.
pub fn idle_input_checks(input: &mut dyn trino_core::Input) -> Result<(), &'static str> {
    for _ in 0..3 {
        let s = input.poll();
        if s.any_button() {
            return Err("input: a button reads held with nothing pressed");
        }
        if !s.keys.is_empty() {
            return Err("input: a key reads held with nothing pressed");
        }
        if s.right_stick != Vec2::ZERO {
            return Err("input: the right stick is off center with nothing pressed");
        }
        if s.triggers != Vec2::ZERO {
            return Err("input: a trigger reads pulled with nothing pressed");
        }
    }
    Ok(())
}

/// Audio v2 through the real backend: a steerable looping voice (start,
/// steer, stop) and a stinger over the music.
pub fn audio_checks(audio: &mut dyn trino_core::Audio) -> Result<(), &'static str> {
    use trino_core::SoundParams;
    let left = SoundParams {
        volume: 0.5,
        pan: -1.0,
        ..SoundParams::DEFAULT
    };
    let voice = audio
        .play_voice(WATER, &left, true)
        .ok_or("no voice for a looping sound")?;
    if !audio.voice_playing(voice) {
        return Err("voice not playing after play_voice");
    }
    audio.set_voice(voice, &SoundParams::DEFAULT);
    audio.stop_voice(voice);
    if audio.voice_playing(voice) {
        return Err("voice still playing after stop_voice");
    }
    audio.play_stinger(FANFARE);
    if !audio.stinger_playing() {
        return Err("stinger not playing");
    }
    audio.play_sound_with(
        WATER,
        &SoundParams {
            volume: 0.2,
            pan: 0.5,
            ..SoundParams::DEFAULT
        },
    );
    Ok(())
}

/// The `audio codecs` step's sounds: the same beep baked as PCM and as the
/// platform's default codec (VADPCM, DSP-ADPCM, Vorbis), with what each
/// proves (issue #53).
pub const AUDIO_CODEC_SOUNDS: [(trino_core::SoundId, &str); 2] = [
    (
        trino_core::SoundId::from_path("sounds/selftest_pcm"),
        "audio codecs: the PCM sound",
    ),
    (
        trino_core::SoundId::from_path("sounds/selftest_codec"),
        "audio codecs: the platform-codec sound",
    ),
];
/// A short track baked as Opus on the N64 (the platform default elsewhere),
/// played through to its end.
pub const AUDIO_OPUS: trino_core::MusicId = trino_core::MusicId::from_path("music/selftest_opus");
/// The streamed track (`[music.theme]`, music streams by default).
pub const AUDIO_STREAM: trino_core::MusicId = trino_core::MusicId::from_path("music/theme");
/// Frames the stream must play for, and the samples it must deliver in
/// them (half a second at the lowest rate a backend uses).
pub const AUDIO_STREAM_FRAMES: u32 = 60;
pub const AUDIO_STREAM_MIN_SAMPLES: u32 = 4_000;
/// Frames a ramp gets to settle (attack and release are 50 ms).
const AUDIO_DUCK_FRAMES: u32 = 15;
/// Frames a one-shot gets to finish before decoding counts as stalled, where
/// the backend has no clock (the consoles).
const AUDIO_SOUND_TIMEOUT: u32 = 120;
/// The same on the audio clock, in seconds, where it has one.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const AUDIO_SOUND_SECONDS: f64 = 2.0;
/// Frames the audio clock may stand still before the output counts as gone
/// (half a minute).
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const AUDIO_STILL_FRAMES: u32 = 1_800;

/// Whether a sound that still plays should have ended by now, asked once a
/// frame from the one after it started. Counted on the audio clock where there
/// is one: a page's frames go on while its output makes no sound, and a sound
/// nobody plays can't end (issue #302).
#[derive(Clone, Copy, Default)]
struct SoundWait {
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    start: f64,
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    last: f64,
    frames: u32,
}

impl SoundWait {
    /// For a sound started now.
    fn new(audio: &dyn trino_core::Audio) -> Self {
        #[cfg(any(target_os = "none", target_os = "horizon"))]
        let _ = audio;
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        let start = audio.audio_clock().unwrap_or(0.0);
        SoundWait {
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            start,
            #[cfg(not(any(target_os = "none", target_os = "horizon")))]
            last: start,
            frames: 0,
        }
    }

    /// One frame more: `late` for a sound that had `times` a beep's time,
    /// another error for an output that stands still.
    fn frame(
        &mut self,
        audio: &dyn trino_core::Audio,
        times: u32,
        late: &'static str,
    ) -> Result<(), &'static str> {
        self.frames += 1;
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        if let Some(t) = audio.audio_clock() {
            if t > self.last {
                (self.last, self.frames) = (t, 0);
            }
            return if t - self.start > times as f64 * AUDIO_SOUND_SECONDS {
                Err(late)
            } else if self.frames > AUDIO_STILL_FRAMES {
                Err("audio: the output stands still (its clock doesn't move)")
            } else {
                Ok(())
            };
        }
        #[cfg(any(target_os = "none", target_os = "horizon"))]
        let _ = audio;
        if self.frames > times * AUDIO_SOUND_TIMEOUT {
            return Err(late);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum CodecPhase {
    Start,
    Sound(usize),
    Opus,
    Stream,
    Stopped,
    Duck,
    Release,
    Done,
}

/// Step `audio codecs` (issue #53) as a state machine, one call per frame
/// (the Web's animation frames drive it; [`audio_codecs`] loops it on PC
/// and consoles): the bus API reads back, each codec plays and finishes,
/// an Opus/default-codec track plays to its end, the streamed track
/// delivers samples with no underruns and releases its buffers, and a duck
/// rule ramps the music down and back. Leaves the buses as it found them.
pub struct AudioCodecs {
    phase: CodecPhase,
    frames: u32,
    voice: Option<trino_core::VoiceId>,
    wait: SoundWait,
    volumes: [f32; trino_core::Bus::COUNT],
    base: trino_core::AudioStats,
    /// The stats after the stream played (what the runners log).
    pub streamed: trino_core::AudioStats,
}

impl Default for AudioCodecs {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioCodecs {
    pub const DUCK: trino_core::DuckRule =
        trino_core::DuckRule::new(trino_core::Bus::Sfx, trino_core::Bus::Music, 0.4, 50, 50);

    pub fn new() -> Self {
        AudioCodecs {
            phase: CodecPhase::Start,
            frames: 0,
            voice: None,
            wait: SoundWait::default(),
            volumes: [1.0; trino_core::Bus::COUNT],
            base: trino_core::AudioStats::default(),
            streamed: trino_core::AudioStats::default(),
        }
    }

    /// Advance by one frame (call it, then let a frame of audio play). True
    /// once the step passed.
    pub fn step(&mut self, audio: &mut dyn trino_core::Audio) -> Result<bool, &'static str> {
        use trino_core::{Bus, SoundParams};
        self.frames += 1;
        match self.phase {
            CodecPhase::Start => {
                for b in Bus::ALL {
                    self.volumes[b.index()] = audio.bus_volume(b);
                }
                audio.set_bus_volume(Bus::Sfx, 0.5);
                if (audio.bus_volume(Bus::Sfx) - 0.5).abs() > 0.01 {
                    return Err("audio codecs: a bus volume doesn't read back");
                }
                audio.set_master_volume(0.75);
                audio.set_music_volume(0.6);
                if (audio.bus_volume(Bus::Master) - 0.75).abs() > 0.01
                    || (audio.bus_volume(Bus::Music) - 0.6).abs() > 0.01
                {
                    return Err("audio codecs: set_master/music_volume don't map to the buses");
                }
                audio.set_bus_muted(Bus::Ui, true);
                if !audio.bus_muted(Bus::Ui) || audio.bus_muted(Bus::Sfx) {
                    return Err("audio codecs: a bus mute doesn't read back");
                }
                audio.set_bus_muted(Bus::Ui, false);
                self.restore(audio);
                if audio.audio_stats().resident_bytes == 0 {
                    return Err("audio codecs: no sound memory reported");
                }
                self.start_sound(audio, 0)?;
            }
            CodecPhase::Sound(i) => {
                let v = self.voice.ok_or("audio codecs: lost the voice")?;
                // `start_sound` saw it playing; how soon it ends depends on
                // the frame time (a slow frame outlasts a 0.15 s beep).
                if !audio.voice_playing(v) {
                    if i + 1 < AUDIO_CODEC_SOUNDS.len() {
                        self.start_sound(audio, i + 1)?;
                    } else {
                        audio.play_music(AUDIO_OPUS, false);
                        self.wait = SoundWait::new(audio);
                        self.enter(CodecPhase::Opus);
                    }
                } else {
                    let late = "audio codecs: a sound never finished (decoding stalled)";
                    self.wait.frame(audio, 1, late)?;
                }
            }
            CodecPhase::Opus => {
                let s = audio.audio_stats();
                if self.frames == 2 && s.voices == 0 {
                    return Err("audio codecs: the Opus/codec track isn't playing");
                }
                if self.frames > 2 && s.voices == 0 {
                    audio.play_music(AUDIO_STREAM, false);
                    self.base = audio.audio_stats();
                    self.enter(CodecPhase::Stream);
                } else {
                    let late = "audio codecs: the Opus/codec track never finished";
                    self.wait.frame(audio, 1, late)?;
                }
            }
            CodecPhase::Stream => {
                if self.frames >= AUDIO_STREAM_FRAMES {
                    let s = audio.audio_stats();
                    if s.streams == 0 || s.stream_bytes == 0 {
                        return Err("audio codecs: the music isn't streaming");
                    }
                    let got = s.streamed_frames.wrapping_sub(self.base.streamed_frames);
                    if got < AUDIO_STREAM_MIN_SAMPLES {
                        return Err("audio codecs: the stream delivered too few samples");
                    }
                    if s.underruns != self.base.underruns {
                        return Err("audio codecs: the stream underran");
                    }
                    self.streamed = s;
                    audio.stop_music();
                    self.enter(CodecPhase::Stopped);
                }
            }
            CodecPhase::Stopped => {
                if self.frames >= 2 {
                    if audio.audio_stats().streams != 0 {
                        return Err("audio codecs: a stopped stream kept its buffers");
                    }
                    audio.set_duck(Self::DUCK);
                    audio.play_music(AUDIO_STREAM, true);
                    let v = audio
                        .play_voice(WATER, &SoundParams::DEFAULT, true)
                        .ok_or("audio codecs: no voice for the ducking sound")?;
                    self.voice = Some(v);
                    self.enter(CodecPhase::Duck);
                }
            }
            CodecPhase::Duck => {
                if self.frames >= AUDIO_DUCK_FRAMES {
                    if audio.bus_duck(Bus::Music) > 0.45 {
                        return Err("audio codecs: the music didn't duck under the sfx");
                    }
                    if let Some(v) = self.voice.take() {
                        audio.stop_voice(v);
                    }
                    self.enter(CodecPhase::Release);
                }
            }
            CodecPhase::Release => {
                if self.frames >= AUDIO_DUCK_FRAMES {
                    if audio.bus_duck(Bus::Music) < 0.95 {
                        return Err("audio codecs: the music didn't come back after the duck");
                    }
                    let mut off = Self::DUCK;
                    off.level = 1.0;
                    audio.set_duck(off);
                    audio.stop_music();
                    self.restore(audio);
                    self.enter(CodecPhase::Done);
                }
            }
            CodecPhase::Done => {}
        }
        Ok(self.phase == CodecPhase::Done)
    }

    fn enter(&mut self, phase: CodecPhase) {
        self.phase = phase;
        self.frames = 0;
    }

    fn start_sound(
        &mut self,
        audio: &mut dyn trino_core::Audio,
        i: usize,
    ) -> Result<(), &'static str> {
        let (id, what) = AUDIO_CODEC_SOUNDS[i];
        let v = audio
            .play_voice(id, &trino_core::SoundParams::DEFAULT, false)
            .ok_or(what)?;
        if !audio.voice_playing(v) {
            return Err(what);
        }
        self.voice = Some(v);
        self.wait = SoundWait::new(audio);
        self.enter(CodecPhase::Sound(i));
        Ok(())
    }

    fn restore(&self, audio: &mut dyn trino_core::Audio) {
        for b in trino_core::Bus::ALL {
            audio.set_bus_volume(b, self.volumes[b.index()]);
        }
    }
}

/// [`AudioCodecs`] to the end: `frame` lets one frame of audio play (the
/// consoles poll their audio and wait a vblank; the PC renders 1/60 s
/// offline). The stats after the stream played, for the runners' logs.
pub fn audio_codecs<A: trino_core::Audio>(
    audio: &mut A,
    mut frame: impl FnMut(&mut A),
) -> Result<trino_core::AudioStats, &'static str> {
    let mut step = AudioCodecs::new();
    while !step.step(audio)? {
        frame(audio);
    }
    Ok(step.streamed)
}

/// `audio control`'s pitched sound (22.05 kHz: 2× stays within the N64's
/// 44.1 kHz channel limit) and its pitches, fastest first.
pub const AUDIO_PITCH_SOUND: trino_core::SoundId =
    trino_core::SoundId::from_path("sounds/water_splash");
const AUDIO_PITCHES: [f32; 3] = [2.0, 1.0, 0.5];
/// The PC's and the Web's wider range (#198): 3× and 0.3×, checked only
/// where [`trino_core::AudioFeatures::pitch_min`] goes below the portable one.
/// Not built for the N64 (`target_os = "none"`): it plays the portable range
/// and refuses a held bus, which the read-backs hold it to, and its 4 MB tier
/// has no heap to spare for phases that can't run there.
#[cfg(not(target_os = "none"))]
const AUDIO_WIDE_PITCHES: [f32; 2] = [3.0, 0.3];
/// Frames a music check waits (a quarter of a second at 60 fps).
const AUDIO_SETTLE: u32 = 15;
/// A paused stream's chunk in flight lands within these frames.
const AUDIO_PAUSE_FILL: u32 = 5;

#[derive(Clone, Copy, PartialEq, Debug)]
enum ControlPhase {
    Start,
    Pitch(u8),
    #[cfg(not(target_os = "none"))]
    Wide(u8),
    #[cfg(not(target_os = "none"))]
    BusPlay,
    #[cfg(not(target_os = "none"))]
    BusHeld,
    #[cfg(not(target_os = "none"))]
    BusResumed,
    Play,
    Paused,
    Resumed,
    Crossfade,
    Layers,
    Done,
}

/// An `Option<f32>` from the backend as a plain float (`none` when absent),
/// out of line: no N64 float op ever reads an unset payload (Pitfalls).
#[inline(never)]
fn plain(v: Option<f32>, none: f32) -> f32 {
    match v {
        Some(x) => x,
        None => none,
    }
}

/// Step `audio control` (Bongo-Kart #175, #177, #179; ADR 0044) as a state
/// machine, one call per frame like [`AudioCodecs`]. What the backend says
/// it does ([`trino_core::Audio::audio_features`]) is held to what it does:
/// - a bus filter (low-pass, high-pass, band-pass), the music's pan and a bus
///   hold read back only where the backend has them;
/// - a voice on a held bus is still playing long after it would have ended,
///   and goes on from where it was when the bus is released;
/// - a sound at 3× and at 0.3× lasts about a third and 3.3 times as long
///   where the backend's pitch range is the wide one;
/// - a [`trino_core::VoicePool`] over the backend's voices keeps its budget:
///   a lower priority is refused, a higher one takes the lowest's slot, a
///   loop out of range goes virtual;
/// - one sound at 2×, 1× and 0.5× lasts in that order, each at least 1.5×
///   the last;
/// - paused music stops pulling stream samples (and holds its position),
///   then goes on; a synced crossfade keeps the position; a layer fades in.
pub struct AudioControl {
    phase: ControlPhase,
    frames: u32,
    features: trino_core::AudioFeatures,
    voice: Option<trino_core::VoiceId>,
    wait: SoundWait,
    started: u32,
    /// Position and stream samples when a music check began.
    held: f32,
    streamed: u32,
    /// How long each pitch played (µs), for the runners' logs.
    pub took: [u32; 3],
    /// How long the wide pitches played (µs).
    #[cfg(not(target_os = "none"))]
    wide: [u32; 2],
}

impl Default for AudioControl {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioControl {
    pub fn new() -> Self {
        AudioControl {
            phase: ControlPhase::Start,
            frames: 0,
            features: trino_core::AudioFeatures::NONE,
            voice: None,
            wait: SoundWait::default(),
            started: 0,
            held: 0.0,
            streamed: 0,
            took: [0; 3],
            #[cfg(not(target_os = "none"))]
            wide: [0; 2],
        }
    }

    /// Advance by one frame at `now_us` (any microsecond clock; it may
    /// wrap). True once the step passed.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn step(
        &mut self,
        audio: &mut dyn trino_core::Audio,
        now_us: u32,
    ) -> Result<bool, &'static str> {
        self.frames += 1;
        let f = self.features;
        match self.phase {
            ControlPhase::Start => {
                self.features = audio.audio_features();
                features_read_back(audio, &self.features)?;
                voice_pool_holds_its_budget(audio)?;
                if self.features.pitch {
                    self.play_at(audio, AUDIO_PITCHES[0], ControlPhase::Pitch(0), now_us)?;
                } else {
                    self.music(audio)?;
                }
            }
            ControlPhase::Pitch(i) => {
                let v = self.voice.ok_or("audio control: lost the pitched voice")?;
                if !audio.voice_playing(v) {
                    self.took[i as usize] = now_us.wrapping_sub(self.started);
                    if (i as usize) + 1 < AUDIO_PITCHES.len() {
                        let next = i as usize + 1;
                        self.play_at(
                            audio,
                            AUDIO_PITCHES[next],
                            ControlPhase::Pitch(i + 1),
                            now_us,
                        )?;
                    } else {
                        // Each about twice the last (the backends detect an
                        // end up to a frame late).
                        let [fast, normal, slow] = self.took;
                        if !(normal >= fast + fast / 2 && slow >= normal + normal / 2) {
                            return Err("audio control: pitch didn't scale the sound's length");
                        }
                        self.after_pitch(audio, now_us)?;
                    }
                } else {
                    self.wait
                        .frame(audio, 4, "audio control: a pitched sound never finished")?;
                }
            }
            #[cfg(not(target_os = "none"))]
            ControlPhase::Wide(i) => {
                let v = self.voice.ok_or("audio control: lost the pitched voice")?;
                if !audio.voice_playing(v) {
                    self.wide[i as usize] = now_us.wrapping_sub(self.started);
                    if i == 0 {
                        let slow = AUDIO_WIDE_PITCHES[1];
                        self.play_at(audio, slow, ControlPhase::Wide(1), now_us)?;
                    } else {
                        // 3× lasts a third of a length and 0.3× three and a
                        // third: halved and two and a half are the slack.
                        let normal = self.took[1];
                        if !(self.wide[0] <= normal / 2 && self.wide[1] >= normal * 5 / 2) {
                            return Err("audio control: the wide pitch range didn't scale a sound");
                        }
                        self.bus_or_music(audio, now_us)?;
                    }
                } else {
                    self.wait.frame(
                        audio,
                        8,
                        "audio control: a wide-pitched sound never finished",
                    )?;
                }
            }
            #[cfg(not(target_os = "none"))]
            ControlPhase::BusPlay => {
                // A quarter played, then the bus is held.
                if now_us.wrapping_sub(self.started) >= self.took[1] / 4 {
                    audio.pause_bus(trino_core::Bus::Sfx);
                    if !audio.bus_paused(trino_core::Bus::Sfx) {
                        return Err("audio control: the bus didn't pause");
                    }
                    self.enter(ControlPhase::BusHeld);
                }
            }
            #[cfg(not(target_os = "none"))]
            ControlPhase::BusHeld => {
                // Twice its length later it would be long over; held, it is
                // still there, and goes on once released.
                if now_us.wrapping_sub(self.started) >= self.took[1] * 2 {
                    let v = self.voice.ok_or("audio control: lost the held voice")?;
                    if !audio.voice_playing(v) {
                        return Err("audio control: a voice on a held bus ended");
                    }
                    audio.resume_bus(trino_core::Bus::Sfx);
                    if audio.bus_paused(trino_core::Bus::Sfx) {
                        return Err("audio control: the bus didn't resume");
                    }
                    self.started = now_us;
                    self.wait = SoundWait::new(audio);
                    self.enter(ControlPhase::BusResumed);
                }
            }
            #[cfg(not(target_os = "none"))]
            ControlPhase::BusResumed => {
                let v = self.voice.ok_or("audio control: lost the held voice")?;
                if !audio.voice_playing(v) {
                    // It had a quarter played: most of a length is left.
                    if now_us.wrapping_sub(self.started) < self.took[1] / 2 {
                        return Err("audio control: a held voice didn't go on from where it was");
                    }
                    self.music(audio)?;
                } else {
                    self.wait
                        .frame(audio, 8, "audio control: a resumed voice never finished")?;
                }
            }
            ControlPhase::Play => {
                if self.frames >= AUDIO_SETTLE {
                    audio.pause_music();
                    if !audio.music_paused() {
                        return Err("audio control: the music didn't pause");
                    }
                    self.held = plain(audio.music_position(), -1.0);
                    self.enter(ControlPhase::Paused);
                }
            }
            ControlPhase::Paused => {
                if self.frames == AUDIO_PAUSE_FILL {
                    self.streamed = audio.audio_stats().streamed_frames;
                }
                if self.frames >= AUDIO_PAUSE_FILL + AUDIO_SETTLE {
                    if audio.audio_stats().streamed_frames != self.streamed {
                        return Err("audio control: paused music kept pulling stream samples");
                    }
                    let at = plain(audio.music_position(), -1.0);
                    if f.music_position && !(at >= 0.0 && (at - self.held).abs() < 0.02) {
                        return Err("audio control: paused music moved");
                    }
                    audio.resume_music();
                    if audio.music_paused() {
                        return Err("audio control: the music didn't resume");
                    }
                    self.enter(ControlPhase::Resumed);
                }
            }
            ControlPhase::Resumed => {
                if self.frames >= AUDIO_SETTLE {
                    if audio.audio_stats().streamed_frames == self.streamed {
                        return Err("audio control: resumed music pulled no stream samples");
                    }
                    let at = plain(audio.music_position(), -1.0);
                    if f.music_position && at <= self.held + 0.1 {
                        return Err("audio control: resumed music didn't go on");
                    }
                    if f.crossfade {
                        // To itself, in sync: the position carries over.
                        audio.crossfade_music(AUDIO_STREAM, true, 100, true);
                        let after = plain(audio.music_position(), -1.0);
                        if f.music_position && (after - at).abs() >= 0.2 {
                            return Err("audio control: a synced crossfade lost the position");
                        }
                        self.held = after;
                        self.enter(ControlPhase::Crossfade);
                    } else {
                        self.layers(audio)?;
                    }
                }
            }
            ControlPhase::Crossfade => {
                if self.frames >= AUDIO_SETTLE {
                    let at = plain(audio.music_position(), -1.0);
                    if f.music_position && at <= self.held + 0.1 {
                        return Err("audio control: the crossfaded track doesn't play");
                    }
                    self.layers(audio)?;
                }
            }
            ControlPhase::Layers => {
                if self.frames >= AUDIO_SETTLE {
                    if plain(audio.music_layer(1), -1.0) < 0.99 {
                        return Err("audio control: a music layer didn't fade in");
                    }
                    audio.stop_music();
                    self.enter(ControlPhase::Done);
                }
            }
            ControlPhase::Done => {}
        }
        Ok(self.phase == ControlPhase::Done)
    }

    fn enter(&mut self, phase: ControlPhase) {
        self.phase = phase;
        self.frames = 0;
    }

    fn play_at(
        &mut self,
        audio: &mut dyn trino_core::Audio,
        pitch: f32,
        phase: ControlPhase,
        now_us: u32,
    ) -> Result<(), &'static str> {
        let params = trino_core::SoundParams {
            pitch,
            ..trino_core::SoundParams::DEFAULT
        };
        let v = audio
            .play_voice(AUDIO_PITCH_SOUND, &params, false)
            .ok_or("audio control: no voice for the pitched sound")?;
        self.voice = Some(v);
        self.wait = SoundWait::new(audio);
        self.started = now_us;
        self.enter(phase);
        Ok(())
    }

    /// After the pitches (#198): the wide range where the backend has it,
    /// then a held bus where it does, then the music checks.
    #[cfg(not(target_os = "none"))]
    fn after_pitch(
        &mut self,
        audio: &mut dyn trino_core::Audio,
        now_us: u32,
    ) -> Result<(), &'static str> {
        if self.features.pitch_min < trino_core::PITCH_MIN {
            let wide = AUDIO_WIDE_PITCHES[0];
            self.play_at(audio, wide, ControlPhase::Wide(0), now_us)
        } else {
            self.bus_or_music(audio, now_us)
        }
    }

    /// The N64 plays the portable range and refuses a held bus.
    #[cfg(target_os = "none")]
    fn after_pitch(
        &mut self,
        audio: &mut dyn trino_core::Audio,
        _now_us: u32,
    ) -> Result<(), &'static str> {
        self.music(audio)
    }

    /// Holding a bus where the backend does: a sound on the effects bus is
    /// held a quarter in; else straight to the music checks.
    #[cfg(not(target_os = "none"))]
    fn bus_or_music(
        &mut self,
        audio: &mut dyn trino_core::Audio,
        now_us: u32,
    ) -> Result<(), &'static str> {
        if !self.features.bus_pause {
            return self.music(audio);
        }
        let params = trino_core::SoundParams::DEFAULT.on(trino_core::Bus::Sfx);
        let v = audio
            .play_voice(AUDIO_PITCH_SOUND, &params, false)
            .ok_or("audio control: no voice for the bus pause")?;
        self.voice = Some(v);
        self.started = now_us;
        self.enter(ControlPhase::BusPlay);
        Ok(())
    }

    /// The music checks where the backend pauses; else pausing must be
    /// harmless and the step ends.
    fn music(&mut self, audio: &mut dyn trino_core::Audio) -> Result<(), &'static str> {
        if self.features.music_pause {
            audio.play_music(AUDIO_STREAM, true);
            self.enter(ControlPhase::Play);
        } else {
            audio.pause_music();
            if audio.music_paused() {
                return Err("audio control: music paused on a backend without pause");
            }
            audio.resume_music();
            self.enter(ControlPhase::Done);
        }
        Ok(())
    }

    /// Two layers where the backend has them: the first at full, the
    /// second silent until faded in.
    fn layers(&mut self, audio: &mut dyn trino_core::Audio) -> Result<(), &'static str> {
        if self.features.music_layers < 2 {
            audio.stop_music();
            self.enter(ControlPhase::Done);
            return Ok(());
        }
        audio.play_music_layers(&[AUDIO_STREAM, AUDIO_OPUS], true);
        let (a, b) = (
            plain(audio.music_layer(0), -1.0),
            plain(audio.music_layer(1), -1.0),
        );
        if a != 1.0 || b != 0.0 {
            return Err("audio control: music layers don't start at 1 and 0");
        }
        audio.set_music_layer(1, 1.0, 100);
        self.enter(ControlPhase::Layers);
        Ok(())
    }
}

/// What the backend says it does is what it reads back (#198): each bus
/// filter kind exactly where [`trino_core::AudioFeatures::filters`] says, the
/// music's pan, and a bus held. Nothing is kept where it isn't done. A float
/// is read only where the backend does the thing (an unset payload).
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn features_read_back(
    audio: &mut dyn trino_core::Audio,
    f: &trino_core::AudioFeatures,
) -> Result<(), &'static str> {
    use trino_core::{Bus, BusFilter};
    let kinds = [
        BusFilter::LowPass { cutoff_hz: 800.0 },
        BusFilter::HighPass { cutoff_hz: 300.0 },
        BusFilter::BandPass {
            low_hz: 300.0,
            high_hz: 3000.0,
        },
    ];
    for k in kinds {
        audio.set_bus_filter(Bus::Sfx, Some(k));
        let got = audio.bus_filter(Bus::Sfx);
        let ok = if f.filters(&k) {
            got == Some(k)
        } else {
            got.is_none()
        };
        audio.set_bus_filter(Bus::Sfx, None);
        if !ok || audio.bus_filter(Bus::Sfx).is_some() {
            return Err("audio control: a feature doesn't read back as the backend says");
        }
    }
    audio.set_music_pan(0.5);
    let want = if f.music_pan { 0.5f32.to_bits() } else { 0 };
    let pan_ok = audio.music_pan().to_bits() == want;
    audio.set_music_pan(0.0);
    if !pan_ok {
        return Err("audio control: a feature doesn't read back as the backend says");
    }
    audio.pause_bus(Bus::Ui);
    let held = audio.bus_paused(Bus::Ui);
    audio.resume_bus(Bus::Ui);
    if held != f.bus_pause || audio.bus_paused(Bus::Ui) {
        return Err("audio control: a feature doesn't read back as the backend says");
    }
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    {
        voice_position_reads_back(audio)?;
        music_voice_and_width_read_back(audio, f)?;
    }
    Ok(())
}

/// A music asset plays as a voice, which is no stinger, and the music's width
/// reads back, where the backend says so (#297). Not on the consoles: both do
/// the trait's nothing (`crates/core/tests/audio.rs`), and code is RAM there.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
fn music_voice_and_width_read_back(
    audio: &mut dyn trino_core::Audio,
    f: &trino_core::AudioFeatures,
) -> Result<(), &'static str> {
    audio.set_music_width(0.5);
    let width = audio.music_width();
    audio.set_music_width(1.0);
    if width != if f.music_width { 0.5 } else { 1.0 } {
        return Err("audio control: the music's width doesn't read back as the backend says");
    }
    // Looped: with no output device a one-shot is over at once.
    let v = audio.play_music_voice(AUDIO_STREAM, &trino_core::SoundParams::DEFAULT, true);
    let plays = v.is_some_and(|v| {
        let ok = audio.voice_playing(v) && !audio.stinger_playing();
        audio.stop_voice(v);
        ok && !audio.voice_playing(v)
    });
    if plays != f.music_voice {
        return Err("audio control: a music asset isn't a voice as the backend says");
    }
    Ok(())
}

/// A voice sent to a position is there, to the sample (#269): on a held bus,
/// so no time passes between the two calls.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
fn voice_position_reads_back(audio: &mut dyn trino_core::Audio) -> Result<(), &'static str> {
    use trino_core::{Bus, SoundParams};
    audio.pause_bus(Bus::Sfx);
    let v = audio.play_voice(AUDIO_PITCH_SOUND, &SoundParams::DEFAULT.on(Bus::Sfx), false);
    let ok = v.is_some_and(|v| {
        let there = audio.set_voice_position(v, 0.1) && {
            let at = audio.voice_position(v).unwrap_or(-1.0);
            (at - 0.1).abs() <= 1.0 / 22_050.0
        };
        audio.stop_voice(v);
        there && audio.voice_position(v).is_none()
    });
    audio.resume_bus(Bus::Sfx);
    if audio.audio_clock().is_some() != audio.audio_features().schedule {
        return Err("audio control: a clock where nothing can be scheduled, or none where it can");
    }
    // One a minute ahead on the mixer's clock waits at its start.
    let at = audio.audio_clock().unwrap_or(0.0) + 60.0;
    let waits = !audio.audio_features().schedule
        || audio
            .schedule_voice(AUDIO_PITCH_SOUND, &SoundParams::DEFAULT, false, at)
            .is_some_and(|v| {
                let ok = audio.voice_playing(v) && audio.voice_position(v) == Some(0.0);
                audio.stop_voice(v);
                ok
            });
    if !waits {
        return Err("audio control: a scheduled voice doesn't wait for its time");
    }
    if audio.audio_features().schedule {
        scheduled_music_changes(audio, at)?;
    }
    if ok {
        Ok(())
    } else {
        Err("audio control: a voice isn't where it was sent")
    }
}

/// One music change waits at a time (ADR 0076): counted in playing tracks,
/// with times too far ahead (`at`, a minute) to come.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
fn scheduled_music_changes(audio: &mut dyn trino_core::Audio, at: f64) -> Result<(), &'static str> {
    audio.stop_music();
    let none = audio.audio_stats().voices;
    audio.play_music(AUDIO_STREAM, true);
    let check = |audio: &mut dyn trino_core::Audio, tracks: u16, what| {
        if audio.audio_stats().voices == none + tracks {
            Ok(())
        } else {
            Err(what)
        }
    };
    audio.schedule_music_layers(&[AUDIO_OPUS], true, at);
    audio.schedule_music_crossfade(&[AUDIO_STREAM], true, at - 30.0, 100, true);
    check(
        audio,
        2,
        "audio control: a second music change keeps the first",
    )?;
    audio.pause_music();
    check(
        audio,
        2,
        "audio control: a pause drops the music a change waits for",
    )?;
    audio.resume_music();
    check(
        audio,
        2,
        "audio control: a resume drops the music a change waits for",
    )?;
    audio.cancel_music_change();
    check(audio, 1, "audio control: a music change isn't called off")?;
    if plain(audio.music_layer(0), -1.0) != 1.0 {
        return Err("audio control: the music isn't itself after a change is called off");
    }
    audio.schedule_music_layers(&[AUDIO_OPUS], true, at);
    audio.crossfade_music_layers(&[AUDIO_STREAM], true, 100);
    check(
        audio,
        2,
        "audio control: a crossfade keeps the change that waited",
    )?;
    audio.stop_music();
    check(
        audio,
        0,
        "audio control: a scheduled track outlives stop_music",
    )
}

/// A [`trino_core::VoicePool`] of two over the backend's voices, each a
/// different sound (the N64 plays a sound on one channel at a time). Two:
/// each voice channel the N64 plays on keeps a sample buffer, heap the base
/// console's self-test is short of.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn voice_pool_holds_its_budget(audio: &mut dyn trino_core::Audio) -> Result<(), &'static str> {
    use trino_core::{Listener, SoundEmitter, SoundId, Vec3, VoicePool};
    const RIVER: SoundId = SoundId::from_path("sounds/river_flow");
    const BEEP: SoundId = SoundId::from_path("sounds/beep");
    const COIN: SoundId = SoundId::from_path("sounds/coin");
    let mut pool = VoicePool::<2>::new();
    pool.set_listener(
        Listener {
            pos: Vec3::ZERO,
            right: Vec3::new(1.0, 0.0, 0.0),
        },
        Vec3::ZERO,
    );
    let at = |sound, x: f32, priority, looped| SoundEmitter {
        looped,
        priority,
        volume: 0.3,
        ..SoundEmitter::new(sound, Vec3::new(x, 0.0, 0.0), 10.0)
    };
    let water = pool.play_voice_at(audio, &at(WATER, 1.0, 1, true));
    let river = pool.play_voice_at(audio, &at(RIVER, -1.0, 2, true));
    let (Some(water), Some(river)) = (water, river) else {
        pool.stop_all(audio);
        return Err("audio control: the voice pool got no voices");
    };
    let refused = pool
        .play_voice_at(audio, &at(BEEP, 0.5, 0, false))
        .is_none();
    let took = pool
        .play_voice_at(audio, &at(COIN, 0.5, 9, false))
        .is_some();
    pool.move_voice(river, Vec3::new(50.0, 0.0, 0.0), Vec3::ZERO);
    pool.update(audio);
    let s = pool.stats();
    let parked = pool.is_playing(river) && !pool.is_audible(river);
    let ok = refused && took && !pool.is_playing(water) && parked;
    pool.stop_all(audio);
    if !ok || s.stolen != 1 || s.refused != 1 || s.virtual_voices != 1 || pool.stats().audible != 0
    {
        return Err("audio control: the voice pool broke its budget or priorities");
    }
    Ok(())
}

/// [`AudioControl`] to the end: `frame` lets one frame of audio play and
/// returns a microsecond clock. How long each pitch played (µs).
pub fn audio_control<A: trino_core::Audio>(
    audio: &mut A,
    mut frame: impl FnMut(&mut A) -> u32,
) -> Result<[u32; 3], &'static str> {
    let mut step = AudioControl::new();
    let mut now = frame(audio);
    while !step.step(audio, now)? {
        now = frame(audio);
    }
    Ok(step.took)
}

/// A smooth-skinned strip (`[models.selftest_strip]`, `skinning = "smooth"`)
/// draws through the two-joint path: its triangle reaches the rasterizer.
pub fn smooth_skin(renderer: &mut dyn Renderer) -> Result<(), &'static str> {
    const STRIP: ModelId = ModelId::from_path("models/selftest_strip");
    renderer.begin_frame(Color::BLACK);
    renderer.set_camera(&Camera3 {
        eye: Vec3::new(0.1, 0.5, -2.0),
        target: Vec3::new(0.1, 0.5, 0.0),
        fov_y: 1.0,
        ..Camera3::DEFAULT
    });
    renderer.draw_model(
        STRIP,
        &Transform3::default(),
        Material::VertexLit,
        &ModelParams {
            double_sided: true,
            ..ModelParams::DEFAULT
        },
    );
    renderer.end_frame();
    if renderer.stats().tris == 0 {
        return Err("smooth-skinned model drew nothing (SKW2 path)");
    }
    Ok(())
}

/// A white card in color slots 0, 1 and 4 (`[models.selftest_slots]`,
/// glTF `_SLOT`).
pub const SLOTS_CARD: ModelId = ModelId::from_path("models/selftest_slots");

/// Color slots and a per-draw palette: the slotted card drawn face-on with
/// a palette shows white (slot 0), the first entry (slot 1) and the fourth
/// (slot 4); drawn again without one it is white everywhere. On the N64
/// both take the RSP (the palette through the colored overlay's palette
/// command, GitHub #122; the ROM's `micro` checks hold it to the CPU path).
/// `Ok(false)` where `read_pixel` is unsupported.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn palette(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -1.5),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let (red, blue) = ([230, 40, 40], [40, 60, 230]);
    let rgb = |c: [u8; 3]| Color::rgb(c[0], c[1], c[2]);
    let view = camera.view();
    let half = camera.fov_y * 0.5;
    let focal = cos(half) / sin(half) * screen.y * 0.5;
    for (palette, want) in [
        (
            Some([rgb(red), Color::WHITE, Color::WHITE, rgb(blue)]),
            [[255, 255, 255], red, blue],
        ),
        (None, [[255, 255, 255]; 3]),
    ] {
        let params = ModelParams {
            shading: Shading::Unlit,
            palette,
            ..ModelParams::DEFAULT
        };
        // Several identical frames: the 3DS LCD is double-buffered.
        for _ in 0..3 {
            renderer.begin_frame(Color::BLACK);
            renderer.set_camera(&camera);
            renderer.set_light(&DEFAULT_LIGHT);
            renderer.draw_model(
                SLOTS_CARD,
                &Transform3::default(),
                Material::VertexLit,
                &params,
            );
            renderer.end_frame();
        }
        // Column centers: slot 0 at x = -0.4, slot 1 at 0, slot 4 at 0.4.
        for (x, want) in [-0.4f32, 0.0, 0.4].into_iter().zip(want) {
            let v = view.transform_point(Vec3::new(x, 0.0, 0.0));
            let px = screen.x * 0.5 + v.x * focal / v.z;
            let py = screen.y * 0.5 - v.y * focal / v.z;
            let Some(got) = renderer.read_pixel(px as u32, py as u32) else {
                return Ok(false);
            };
            let close = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 48;
            if !(close(got.r, want[0]) && close(got.g, want[1]) && close(got.b, want[2])) {
                return Err(if palette.is_some() {
                    "palette: a color slot shows the wrong color"
                } else {
                    "palette: without a palette the card is not its baked white"
                });
            }
        }
    }
    Ok(true)
}

/// Copies the `instancing` step draws.
pub const INSTANCES: usize = 6;

/// The `instancing` step's scene: [`INSTANCES`] small slotted cards in a
/// 3 × 2 grid, each its own tint, two with a palette from the table, and
/// the call's own palette for the rest.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn instancing_scene() -> ([Instance; INSTANCES], [Palette; 2], ModelParams) {
    let rgb = Color::rgb;
    let tints = [
        rgb(255, 80, 80),
        rgb(80, 255, 80),
        rgb(80, 80, 255),
        Color::WHITE,
        rgb(255, 255, 80),
        rgb(80, 255, 255),
    ];
    let palette_index = [0, 1, 0, 2, 7, 1];
    let instances = core::array::from_fn(|i| {
        let (col, row) = ((i % 3) as f32, (i / 3) as f32);
        Instance {
            matrix: Transform3 {
                position: Vec3::new(-0.6 + col * 0.6, 0.35 - row * 0.7, 0.0),
                rotation: Vec3::ZERO,
                scale: Vec3::new(0.45, 0.45, 0.45),
            }
            .matrix(),
            tint: tints[i],
            palette_index: palette_index[i],
        }
    });
    let palettes = [
        [
            rgb(230, 40, 40),
            Color::WHITE,
            Color::WHITE,
            rgb(40, 60, 230),
        ],
        [rgb(40, 200, 40); 4],
    ];
    let params = ModelParams {
        shading: Shading::Unlit,
        tint: rgb(255, 255, 200),
        palette: Some([rgb(200, 120, 40); 4]),
        ..ModelParams::DEFAULT
    };
    (instances, palettes, params)
}

/// Instancing ([`Renderer::draw_model_instances_with`], issue #51): the
/// same copies drawn as separate `draw_model_matrix` calls (their tint and
/// palette worked out here, by the rules [`Instance`] documents) and then
/// in one call must give the same pixels — a grid of probes plus each
/// card's center — and the same counters (the `instanced` count aside:
/// zero for the trait's default loop, one per copy where a backend counts
/// them). Then the first card must show its own tint. `Ok(false)` where
/// `read_pixel` is unsupported (the counters are still compared).
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn instancing(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -2.0),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let (instances, palettes, params) = instancing_scene();
    let view = camera.view();
    let half = camera.fov_y * 0.5;
    let focal = cos(half) / sin(half) * screen.y * 0.5;
    let project = |p: Vec3| {
        let v = view.transform_point(p);
        (
            (screen.x * 0.5 + v.x * focal / v.z) as u32,
            (screen.y * 0.5 - v.y * focal / v.z) as u32,
        )
    };
    // 8 × 6 probes over the screen, then each card's center.
    let mut probes = [(0u32, 0u32); 48 + INSTANCES];
    for (k, p) in probes.iter_mut().enumerate().take(48) {
        let (gx, gy) = ((k % 8) as u32, (k / 8) as u32);
        *p = (
            (gx * 2 + 1) * screen.x as u32 / 16,
            (gy * 2 + 1) * screen.y as u32 / 12,
        );
    }
    for (p, i) in probes[48..].iter_mut().zip(&instances) {
        *p = project(i.matrix.transform_point(Vec3::ZERO));
    }
    let mul = |a: u8, b: u8| ((a as u16 * b as u16 + 127) / 255) as u8;
    let mut seen = [[Color::BLACK; 48 + INSTANCES]; 2];
    let mut stats = [trino_core::FrameStats::default(); 2];
    let mut read = true;
    for (pass, (seen, stats)) in seen.iter_mut().zip(&mut stats).enumerate() {
        // Several identical frames: the 3DS LCD is double-buffered.
        for _ in 0..3 {
            renderer.begin_frame(Color::BLACK);
            renderer.set_camera(&camera);
            renderer.set_light(&DEFAULT_LIGHT);
            if pass == 0 {
                for i in &instances {
                    let (a, b) = (params.tint, i.tint);
                    let palette = match i.palette_index {
                        0 => params.palette,
                        k => palettes.get(k as usize - 1).copied().or(params.palette),
                    };
                    let own = ModelParams {
                        tint: Color::rgba(
                            mul(a.r, b.r),
                            mul(a.g, b.g),
                            mul(a.b, b.b),
                            mul(a.a, b.a),
                        ),
                        palette,
                        ..params
                    };
                    renderer.draw_model_matrix(SLOTS_CARD, &i.matrix, Material::VertexLit, &own);
                }
            } else {
                renderer.draw_model_instances_with(SLOTS_CARD, &instances, &palettes, &params);
            }
            renderer.end_frame();
        }
        *stats = renderer.stats();
        for (c, &(x, y)) in seen.iter_mut().zip(&probes) {
            match renderer.read_pixel(x, y) {
                Some(got) => *c = got,
                None => read = false,
            }
        }
    }
    let [separate, one_call] = stats;
    // The N64 counts its RSP triangles apart (`tnl.rsp_tris`): the cards'
    // palette draws take the overlay there (GitHub #122).
    if separate.models != INSTANCES as u32 || separate.tris + separate.tnl.rsp_tris == 0 {
        return Err("instancing: the separate draws drew nothing");
    }
    let mut tnl = one_call.tnl;
    if tnl.instanced != 0 && tnl.instanced != INSTANCES as u32 {
        return Err("instancing: the instanced count is not one per copy");
    }
    tnl.instanced = separate.tnl.instanced;
    if one_call.models != separate.models || one_call.tris != separate.tris || tnl != separate.tnl {
        return Err("instancing: one call did different work than the separate draws");
    }
    if !read {
        return Ok(false);
    }
    if seen[0] != seen[1] {
        return Err("instancing: one call drew different pixels than the separate draws");
    }
    // The first card: its tint (red) over the call's, slot 0 of the card.
    let c = seen[1][48];
    if !(c.r > 150 && c.g < 120 && c.b < 120) {
        return Err("instancing: the first copy does not show its own tint");
    }
    Ok(true)
}

/// What the `dynamic mesh` step saw.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DynamicProbe {
    /// The quads drew and every probe showed its color.
    Probed,
    /// They drew (the counters say so); no `read_pixel` here (the
    /// browsers).
    Skipped,
    /// The target draws no dynamic meshes (`Caps::max_dynamic_vertices`
    /// 0): a game doesn't send it any (strict mode would stop it).
    NoneHere,
}

/// Dynamic meshes ([`Renderer::draw_mesh`]): a red quad on the left and a
/// green one on the right written in one frame, then only the left one,
/// rewritten blue, in the next. Where the target draws them (the PC, the
/// Web), each probe shows its quad's color of that frame (the right one
/// black once it's gone), and the counters say two draws, then one, none
/// refused. The consoles and the PC's console profiles draw none
/// (`Caps::max_dynamic_vertices` 0): the step only reads the caps there.
#[inline(never)]
#[cfg(any(target_os = "none", target_os = "horizon"))]
pub fn dynamic_mesh(_: &mut dyn Renderer) -> Result<DynamicProbe, &'static str> {
    // No console has dynamic meshes (`Caps::max_dynamic_vertices` 0).
    Ok(DynamicProbe::NoneHere)
}

/// See above.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
#[inline(never)]
pub fn dynamic_mesh(renderer: &mut dyn Renderer) -> Result<DynamicProbe, &'static str> {
    use trino_core::{DynVertex, DynamicMesh};
    let caps = *renderer.caps();
    if caps.max_dynamic_vertices == 0 {
        return Ok(DynamicProbe::NoneHere);
    }
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -2.0),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let view = camera.view();
    let half = camera.fov_y * 0.5;
    let focal = cos(half) / sin(half) * screen.y * 0.5;
    let project = |x: f32| {
        let v = view.transform_point(Vec3::new(x, 0.0, 0.0));
        (
            (screen.x * 0.5 + v.x * focal / v.z) as u32,
            (screen.y * 0.5 - v.y * focal / v.z) as u32,
        )
    };
    let quad = |x: f32, c: Color| {
        let n = Vec3::new(0.0, 0.0, -1.0);
        [(0.0, -0.3), (0.5, -0.3), (0.5, 0.3), (0.0, 0.3)]
            .map(|(dx, y)| DynVertex::new(Vec3::new(x + dx, y, 0.0), n, c))
    };
    let tris = [0u16, 2, 1, 0, 3, 2];
    let params = ModelParams {
        shading: Shading::Unlit,
        double_sided: true,
        ..ModelParams::DEFAULT
    };
    let (red, green, blue) = (
        Color::rgb(230, 30, 30),
        Color::rgb(30, 230, 30),
        Color::rgb(30, 30, 230),
    );
    let probes = [project(-0.45), project(0.45)];
    let mut seen = [[Color::BLACK; 2]; 2];
    let mut stats = [trino_core::FrameStats::default(); 2];
    let mut read = true;
    for pass in 0..2 {
        // Several identical frames: the 3DS LCD is double-buffered.
        for _ in 0..3 {
            renderer.begin_frame(Color::BLACK);
            renderer.set_camera(&camera);
            renderer.set_light(&DEFAULT_LIGHT);
            let left = quad(-0.7, if pass == 0 { red } else { blue });
            renderer.draw_mesh(
                &DynamicMesh::new(&left, &tris),
                &trino_core::Mat34::IDENTITY,
                &params,
            );
            if pass == 0 {
                let right = quad(0.2, green);
                renderer.draw_mesh(
                    &DynamicMesh::new(&right, &tris),
                    &trino_core::Mat34::IDENTITY,
                    &params,
                );
            }
            renderer.end_frame();
        }
        stats[pass] = renderer.stats();
        for (c, &(x, y)) in seen[pass].iter_mut().zip(&probes) {
            match renderer.read_pixel(x, y) {
                Some(got) => *c = got,
                None => read = false,
            }
        }
    }
    let lit = |c: Color| c.r as u32 + c.g as u32 + c.b as u32 > 60;
    let counts = stats.map(|s| (s.dynamic_meshes, s.models, s.dynamic_rejected));
    if counts != [(2, 2, 0), (1, 1, 0)] {
        return Err("dynamic mesh: not two draws, then one");
    }
    if !read {
        return Ok(DynamicProbe::Skipped);
    }
    let is = |c: Color, want: Color| {
        let close = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 48;
        close(c.r, want.r) && close(c.g, want.g) && close(c.b, want.b)
    };
    if !is(seen[0][0], red) || !is(seen[0][1], green) {
        return Err("dynamic mesh: a quad doesn't show its vertex color");
    }
    if !is(seen[1][0], blue) {
        return Err("dynamic mesh: the rewritten quad shows last frame's colors");
    }
    if lit(seen[1][1]) {
        return Err("dynamic mesh: last frame's quad still shows");
    }
    Ok(DynamicProbe::Probed)
}

/// The linear-light tier ([`Renderer::set_linear_light`], ADR 0067): a gray
/// quad under a slanted sun, a three-color ambient and a lamp, one frame
/// with each falloff (the second a glossy half metal that mirrors its
/// surroundings, ADR 0069), shows what `trino_core::lit::shade_linear` works out
/// at its center; then 21 small quads of 21 suns, one more than a uniform
/// block holds, the last one in its own light. The consoles have no such tier and compile none of it.
#[cfg(any(target_os = "none", target_os = "horizon"))]
pub fn linear_light(_: &mut dyn Renderer) -> Result<DynamicProbe, &'static str> {
    Ok(DynamicProbe::NoneHere)
}

/// See above.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn linear_light(renderer: &mut dyn Renderer) -> Result<DynamicProbe, &'static str> {
    use trino_core::lit::{
        self, Ambient, LinearLight, LinearScene, LinearSurface, LocalFalloff, Reflection,
    };
    use trino_core::{DynVertex, DynamicMesh, LocalLight};
    let caps = *renderer.caps();
    if !caps.linear_light {
        return Ok(DynamicProbe::NoneHere);
    }
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -2.0),
        target: Vec3::ZERO,
        ..Camera3::DEFAULT
    };
    let gray = Color::rgb(180, 170, 150);
    let n = Vec3::new(0.0, 0.0, -1.0);
    let quad = [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)]
        .map(|(x, y)| DynVertex::new(Vec3::new(x, y, 0.0), n, gray));
    let sun = Light {
        dir: Vec3::new(0.0, -0.6, 0.8),
        ..DEFAULT_LIGHT
    };
    let lamps = [
        LocalLight::point(Vec3::new(0.0, 0.0, -0.8), Color::rgb(255, 160, 80), 2.0)
            .with_intensity(0.2),
    ];
    // Drawn first, so a target that reads no pixel back draws it too.
    let suns = |i: u32| LinearLight {
        sun: Vec3::new(0.1 + 0.04 * i as f32, 0.5, 0.9 - 0.04 * i as f32),
        ..LinearLight::DEFAULT
    };
    renderer.begin_frame(Color::BLACK);
    renderer.set_camera(&camera);
    renderer.set_light(&sun);
    for i in 0..21 {
        renderer.set_linear_light(Some(&suns(i)));
        // A row across the middle; the last one at the center.
        let x = if i == 20 { 0.0 } else { -1.0 + 0.04 * i as f32 };
        let mut at = trino_core::Mat34::IDENTITY;
        at.m[0] = [0.03, 0.0, 0.0, x];
        at.m[1] = [0.0, 0.1, 0.0, 0.0];
        renderer.draw_mesh(
            &DynamicMesh::new(&quad, &[0, 2, 1, 0, 3, 2]),
            &at,
            &ModelParams {
                double_sided: true,
                ..ModelParams::DEFAULT
            },
        );
    }
    renderer.end_frame();
    let (x, y) = (caps.screen_width as u32 / 2, caps.screen_height as u32 / 2);
    if let Some(got) = renderer.read_pixel(x, y) {
        let want = lit::linear(gray);
        let s = suns(20).sun * 0.8;
        let want = lit::display(Vec3::new(want.x * s.x, want.y * s.y, want.z * s.z));
        if got.r.abs_diff(want.r) > 3 || got.b.abs_diff(want.b) > 3 {
            return Err("linear light: the 21st sun of a frame lights with another's light");
        }
    }
    let surroundings = Reflection {
        sky: Vec3::new(0.3, 0.5, 0.9),
        horizon: Vec3::new(0.7, 0.6, 0.5),
        ground: Vec3::new(0.1, 0.08, 0.05),
        strength: 1.0,
        grazing: 1.0,
    };
    for (falloff, reflection, gloss, metal) in [
        (LocalFalloff::Smooth, Reflection::OFF, 0, 0),
        (LocalFalloff::InverseSquare, surroundings, 102, 128),
    ] {
        let light = LinearLight {
            sun: Vec3::new(0.5, 0.45, 0.4),
            ambient: Ambient::Trilight {
                sky: Vec3::new(0.2, 0.3, 0.5),
                equator: Vec3::new(0.1, 0.12, 0.14),
                ground: Vec3::new(0.05, 0.04, 0.03),
            },
            falloff,
            reflection,
            // Read by the second frame's metal alone (ADR 0083).
            metal_shine: 0.5,
            ..LinearLight::DEFAULT
        };
        renderer.begin_frame(Color::BLACK);
        renderer.set_camera(&camera);
        renderer.set_light(&sun);
        renderer.set_local_lights(&lamps);
        renderer.set_linear_light(Some(&light));
        renderer.draw_mesh(
            &DynamicMesh::new(&quad, &[0, 2, 1, 0, 3, 2]),
            &trino_core::Mat34::IDENTITY,
            &ModelParams {
                double_sided: true,
                gloss,
                metal,
                ..ModelParams::DEFAULT
            },
        );
        renderer.end_frame();
        let (x, y) = (caps.screen_width as u32 / 2, caps.screen_height as u32 / 2);
        let Some(got) = renderer.read_pixel(x, y) else {
            return Ok(DynamicProbe::Skipped);
        };
        let want = lit::display(lit::shade_linear(
            &LinearSurface {
                pos: Vec3::ZERO,
                normal: n,
                albedo: lit::linear(gray),
                emissive: Vec3::ZERO,
                gloss: gloss as f32 / 255.0,
                metal: metal as f32 / 255.0,
            },
            &LinearScene {
                linear: &light,
                sun_dir: sun.dir,
                locals: &lamps,
                wetness: 0.0,
                eye: camera.eye,
            },
            1.0,
        ));
        let off = |a: u8, b: u8| a.abs_diff(b) > 3;
        if off(got.r, want.r) || off(got.g, want.g) || off(got.b, want.b) {
            return Err("linear light: the quad is not the color the core works out");
        }
    }
    Ok(DynamicProbe::Probed)
}

/// A marked lamp's shadow ([`Renderer::set_light_shadows`], ADR 0084): the
/// three frames of [`lamp_shadow_frame`]. The consoles have no such maps
/// and compile none of it.
#[cfg(any(target_os = "none", target_os = "horizon"))]
pub fn lamp_shadow(_: &mut dyn Renderer) -> Result<DynamicProbe, &'static str> {
    Ok(DynamicProbe::NoneHere)
}

/// See above.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn lamp_shadow(renderer: &mut dyn Renderer) -> Result<DynamicProbe, &'static str> {
    let caps = *renderer.caps();
    if caps.max_shadowed_lights == 0 {
        return Ok(DynamicProbe::NoneHere);
    }
    let size = (caps.screen_width.into(), caps.screen_height.into());
    for i in 0..LAMP_SHADOW_FRAMES.len() {
        lamp_shadow_frame(renderer, i);
        if !check_lamp_shadow(i, size, |x, y| renderer.read_pixel(x, y))? {
            return Ok(DynamicProbe::Skipped);
        }
    }
    Ok(DynamicProbe::Probed)
}

/// The sun's cascades ([`ShadowSettings::cascades`], ADR 0135): frames of
/// [`cascades_frame`], three alike, so the third draws over the maps the
/// first two left in the atlas, then two in which the walker moves, so it is
/// drawn over the kept depth of the still sheets. The consoles have no shadow
/// map.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn cascades(renderer: &mut dyn Renderer) -> Result<DynamicProbe, &'static str> {
    let caps = *renderer.caps();
    if caps.shadow_tier != ShadowTier::Map || caps.max_dynamic_vertices == 0 {
        return Ok(DynamicProbe::NoneHere);
    }
    for step in CASCADES_STEPS {
        cascades_frame(renderer, false, step);
    }
    let size = (caps.screen_width.into(), caps.screen_height.into());
    Ok(
        match check_cascades(size, |x, y| renderer.read_pixel(x, y))? {
            true => DynamicProbe::Probed,
            false => DynamicProbe::Skipped,
        },
    )
}

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const CASCADES_CAMERA: Camera3 = Camera3 {
    eye: Vec3::new(0.0, 3.0, -3.0),
    target: Vec3::new(0.0, 0.0, 4.0),
    fov_y: 60.0 * core::f32::consts::PI / 180.0,
    ..Camera3::DEFAULT
};

/// Where the floor is probed, each point in a shadow and beside it: one 4 m
/// from the eye (the first of three maps over 60 m) and one 24 m away.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const CASCADES_PROBES: [(Vec3, Vec3); 2] = [
    (Vec3::ZERO, Vec3::new(1.5, 0.0, 0.0)),
    (Vec3::new(0.0, 0.0, 22.0), Vec3::new(4.0, 0.0, 22.0)),
];

/// The walker's place in each frame of the `cascades` step.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub const CASCADES_STEPS: [u32; 5] = [0, 0, 0, 1, 2];

/// A floor under two sheets, one near and one far, each throwing its shadow
/// aside of itself, with three cascades. A third, the walker, hangs over the
/// near sheet, `step` small steps along: its square over the map reaches the
/// near probes, which its own shadow doesn't.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn cascades_frame(renderer: &mut dyn Renderer, linear: bool, step: u32) {
    use trino_core::{DynVertex, DynamicMesh, Mat34};
    let quad = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .map(|(x, z)| DynVertex::new(Vec3::new(x, 0.0, z), Vec3::new(0.0, 1.0, 0.0), Color::WHITE));
    let quad = DynamicMesh::new(&quad, &[0, 2, 1, 0, 3, 2]);
    renderer.begin_frame(Color::BLACK);
    renderer.set_camera(&CASCADES_CAMERA);
    // 0.8 along x for 0.6 down: a shadow lands 4/3 of a height aside.
    renderer.set_light(&Light {
        dir: Vec3::new(0.8, -0.6, 0.0),
        ambient: 0.4,
        ..Light::DEFAULT
    });
    if linear {
        renderer.set_linear_light(Some(&trino_core::lit::LinearLight::DEFAULT));
    }
    renderer.set_shadows(Some(&ShadowSettings {
        distance: 60.0,
        cascades: 3,
        ..ShadowSettings::DEFAULT
    }));
    let mut sheet = |at: Vec3, half: f32, shadow| {
        let mut m = Mat34::IDENTITY;
        for (axis, to) in [at.x, at.y, at.z].into_iter().enumerate() {
            m.m[axis][axis] = half;
            m.m[axis][3] = to;
        }
        let params = ModelParams {
            double_sided: true,
            shadow,
            ..ModelParams::DEFAULT
        };
        renderer.draw_mesh(&quad, &m, &params);
    };
    sheet(Vec3::new(0.0, 0.0, 30.0), 40.0, ShadowCast::None);
    sheet(Vec3::new(-2.0, 1.5, 0.0), 0.5, ShadowCast::Mesh);
    sheet(Vec3::new(-2.0, 1.5, 22.0), 1.5, ShadowCast::Mesh);
    let walker = Vec3::new(-3.2 + 0.03 * step as f32, 2.4, 0.6);
    sheet(walker, 0.5, ShadowCast::Mesh);
    renderer.end_frame();
}

/// [`cascades_frame`]'s probes in a picture of `size`: each shadowed point
/// darker than the floor beside it. `false` where `read` gives no pixel.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn check_cascades(
    size: (u32, u32),
    mut read: impl FnMut(u32, u32) -> Option<Color>,
) -> Result<bool, &'static str> {
    let view = CASCADES_CAMERA.view();
    let half = CASCADES_CAMERA.fov_y * 0.5;
    let (w, h) = (size.0 as f32, size.1 as f32);
    let focal = cos(half) / sin(half) * h * 0.5;
    let mut luma = |p: Vec3| {
        let v = view.transform_point(p);
        let at = (w * 0.5 + v.x * focal / v.z, h * 0.5 - v.y * focal / v.z);
        read(at.0 as u32, at.1 as u32).map(|c| (c.r as i32 * 3 + c.g as i32 * 6 + c.b as i32) / 10)
    };
    let why = [
        "cascades: no shadow near the camera",
        "cascades: no shadow far from the camera",
    ];
    for ((shadowed, lit), why) in CASCADES_PROBES.into_iter().zip(why) {
        let (Some(a), Some(b)) = (luma(shadowed), luma(lit)) else {
            return Ok(false);
        };
        if a + 30 > b {
            return Err(why);
        }
    }
    Ok(true)
}

/// What each frame of the `lamp shadow` step shows at the picture's middle:
/// the shadows' strength, how far aside each lamp's sheet hangs, the share of
/// each lamp that is left, and what is wrong otherwise.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub const LAMP_SHADOW_FRAMES: [(f32, [f32; 2], [f32; 2], &str); 3] = [
    (
        1.0,
        [0.0, 0.0],
        [0.0, 0.0],
        "lamp shadow: a sheet lets a lamp through",
    ),
    (
        0.6,
        [0.0, 0.0],
        [0.4, 0.4],
        "lamp shadow: a strength of 0.6 doesn't leave 40 % of each lamp",
    ),
    (
        1.0,
        [3.0, 0.0],
        [1.0, 0.0],
        "lamp shadow: the first lamp alone doesn't light the wall",
    ),
];

/// The step's lamps, a warm one above and a cool one below: each stands at
/// another height than its sheet, so a map upside down misses it, and neither
/// sheet is on the other lamp's way.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const LAMP_SHADOW_LAMPS: [trino_core::LocalLight; 2] = [
    trino_core::LocalLight::point(Vec3::new(0.9, 0.5, -1.5), Color::rgb(230, 130, 60), 6.0),
    trino_core::LocalLight::point(Vec3::new(-0.6, -0.9, -1.5), Color::rgb(60, 130, 220), 6.0),
];
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const LAMP_SHADOW_LIGHT: trino_core::lit::LinearLight = trino_core::lit::LinearLight {
    sun: Vec3::ZERO,
    ambient: trino_core::lit::Ambient::Flat(Vec3::new(0.03, 0.05, 0.08)),
    ..trino_core::lit::LinearLight::DEFAULT
};
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const LAMP_SHADOW_CAMERA: Camera3 = Camera3 {
    eye: Vec3::new(0.0, 0.0, -3.0),
    target: Vec3::ZERO,
    ..Camera3::DEFAULT
};

/// Frame `i` of the `lamp shadow` step: a wall under two lamps, and a sheet
/// halfway to each or, in the last one, the first's aside. The maps are drawn
/// in the first, kept in the second and drawn again in the third.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn lamp_shadow_frame(renderer: &mut dyn Renderer, i: usize) {
    use trino_core::{DynVertex, DynamicMesh, LightShadow, Mat34};
    let (strength, aside, ..) = LAMP_SHADOW_FRAMES[i];
    let quad = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(x, y)| {
        DynVertex::new(
            Vec3::new(x, y, 0.0),
            Vec3::new(0.0, 0.0, -1.0),
            Color::WHITE,
        )
    });
    let quad = DynamicMesh::new(&quad, &[0, 2, 1, 0, 3, 2]);
    renderer.begin_frame(Color::BLACK);
    renderer.set_camera(&LAMP_SHADOW_CAMERA);
    renderer.set_linear_light(Some(&LAMP_SHADOW_LIGHT));
    renderer.set_local_lights(&LAMP_SHADOW_LAMPS);
    renderer
        .set_light_shadows(&LAMP_SHADOW_LAMPS.map(|l| LightShadow::of(&l).with_strength(strength)));
    let params = ModelParams {
        double_sided: true,
        shadow: trino_core::ShadowCast::Mesh,
        ..ModelParams::DEFAULT
    };
    renderer.draw_mesh(&quad, &Mat34::IDENTITY, &params);
    for (lamp, aside) in LAMP_SHADOW_LAMPS.iter().zip(aside) {
        let half = lamp.pos * 0.5;
        let mut at = Mat34::IDENTITY;
        for (axis, to) in [half.x + aside, half.y, half.z].into_iter().enumerate() {
            at.m[axis][axis] = 0.2;
            at.m[axis][3] = to;
        }
        renderer.draw_mesh(&quad, &at, &params);
    }
    renderer.end_frame();
}

/// The middle of [`lamp_shadow_frame`] `i`, in a picture of `size`, against
/// the core's color; `false` where `read` gives no pixel.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn check_lamp_shadow(
    i: usize,
    size: (u32, u32),
    mut read: impl FnMut(u32, u32) -> Option<Color>,
) -> Result<bool, &'static str> {
    let (.., left, why) = LAMP_SHADOW_FRAMES[i];
    let Some(got) = read(size.0 / 2, size.1 / 2) else {
        return Ok(false);
    };
    let want = lamp_shadow_color(left);
    let far = |a: u8, b: u8| a.abs_diff(b) > 3;
    if far(got.r, want.r) || far(got.g, want.g) || far(got.b, want.b) {
        return Err(why);
    }
    Ok(true)
}

/// The core's color of the wall's middle with `left` of each lamp.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
fn lamp_shadow_color(left: [f32; 2]) -> Color {
    use trino_core::lit::{self, LinearScene, LinearSurface};
    let wall = LinearSurface {
        pos: Vec3::ZERO,
        normal: Vec3::new(0.0, 0.0, -1.0),
        albedo: Vec3::ONE,
        emissive: Vec3::ZERO,
        gloss: 0.0,
        metal: 0.0,
    };
    let scene = LinearScene {
        linear: &LAMP_SHADOW_LIGHT,
        sun_dir: Vec3::new(0.0, -1.0, 0.0),
        locals: &LAMP_SHADOW_LAMPS,
        wetness: 0.0,
        eye: LAMP_SHADOW_CAMERA.eye,
    };
    lit::display(lit::shade_linear_lamps(&wall, &scene, 1.0, &|i| left[i]))
}

/// No wrong share of either lamp passes for the right one.
#[cfg(test)]
#[test]
fn the_lamp_shadow_probe_tells_every_share_apart() {
    let shares = [0.0, 0.4, 1.0];
    for (.., left, why) in LAMP_SHADOW_FRAMES {
        let want = lamp_shadow_color(left);
        assert!(want.r.max(want.g).max(want.b) < 250, "{why}: saturated");
        for wrong in shares.iter().flat_map(|a| shares.map(|b| [*a, b])) {
            let got = lamp_shadow_color(wrong);
            let far = |a: u8, b: u8| a.abs_diff(b) > 10;
            assert!(
                wrong == left || far(got.r, want.r) || far(got.g, want.g) || far(got.b, want.b),
                "{wrong:?} passes for {left:?}"
            );
        }
    }
}

/// Linear blending ([`Renderer::set_linear_blend`], ADR 0068): the frame of
/// [`linear_blend_frame`] shows, class by class, the numbers worked out by
/// hand: `(1, 0.824, 0.247)` at 9 % over sRGB (22, 22, 46) is (88, 72, 48)
/// in linear light and (43, 39, 48) in encoded values. The consoles have no
/// such blend and compile none of it.
#[cfg(any(target_os = "none", target_os = "horizon"))]
pub fn linear_blend(_: &mut dyn Renderer) -> Result<DynamicProbe, &'static str> {
    Ok(DynamicProbe::NoneHere)
}

/// See above.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn linear_blend(renderer: &mut dyn Renderer) -> Result<DynamicProbe, &'static str> {
    if !renderer.caps().linear_blend {
        return Ok(DynamicProbe::NoneHere);
    }
    for post in LINEAR_BLEND_FRAMES {
        linear_blend_frame(renderer, post);
        if !check_linear_blend(post, |x, y| renderer.read_pixel(x, y))? {
            return Ok(DynamicProbe::Skipped);
        }
    }
    planar_once_frame(renderer);
    let size = (renderer.caps().screen_width, renderer.caps().screen_height);
    check_planar_once((size.0 as u32, size.1 as u32), |x, y| {
        renderer.read_pixel(x, y)
    })?;
    Ok(DynamicProbe::Probed)
}

/// The step's frames: without a post stack, and through one whose scene has
/// 64 bits a pixel, then 32 (`ScenePrecision`, ADR 0090).
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub const LINEAR_BLEND_FRAMES: [Option<trino_core::ScenePrecision>; 3] = [
    None,
    Some(trino_core::ScenePrecision::Bits64),
    Some(trino_core::ScenePrecision::Bits32),
];

/// Two planar shadows, one over the other, in a scene of 32 bits a pixel:
/// it has no alpha to mark who darkened a pixel, and the overlap is still
/// as dark as one shadow (ADR 0090).
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn planar_once_frame(renderer: &mut dyn Renderer) {
    use trino_core::{DynVertex, DynamicMesh, ShadowCast, ShadowPlane, ShadowSettings, ShadowTier};
    renderer.begin_frame(Color::BLACK);
    renderer.set_post(Some(&trino_core::PostSettings {
        precision: trino_core::ScenePrecision::Bits32,
        ..trino_core::PostSettings::DEFAULT
    }));
    renderer.set_camera(&PLANAR_ONCE_CAMERA);
    renderer.set_light(&trino_core::Light {
        dir: Vec3::new(0.0, -0.7, -0.7),
        ..DEFAULT_LIGHT
    });
    renderer.set_shadows(Some(&ShadowSettings {
        tier_max: ShadowTier::Planar,
        color: Color::rgba(0, 0, 0, 128),
        ..ShadowSettings::DEFAULT
    }));
    renderer.set_shadow_receivers(&[ShadowPlane::ground(0.0)]);
    let flat = |half: f32| {
        [(-half, -half), (half, -half), (half, half), (-half, half)].map(|(x, z)| {
            DynVertex::new(Vec3::new(x, 0.0, z), Vec3::new(0.0, 1.0, 0.0), Color::WHITE)
        })
    };
    let (floor, tile) = (flat(4.0), flat(0.5));
    let params = |shadow| ModelParams {
        shadow,
        ..flat_gray(200, trino_core::Blend::Alpha)
    };
    let mut quad = |v: &[DynVertex], at: Vec3, shadow| {
        let at = Transform3 {
            position: at,
            ..Transform3::default()
        };
        let mesh = DynamicMesh::new(v, &[0, 1, 2, 0, 2, 3]);
        let params = ModelParams {
            double_sided: true,
            ..params(shadow)
        };
        renderer.draw_mesh(&mesh, &at.matrix(), &params);
    };
    quad(&floor, Vec3::ZERO, ShadowCast::None);
    for x in [-0.25, 0.25] {
        quad(&tile, Vec3::new(x, 0.5, 1.0), ShadowCast::Mesh);
    }
    renderer.end_frame();
}

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const PLANAR_ONCE_CAMERA: Camera3 = Camera3 {
    eye: Vec3::new(0.0, 3.0, -4.0),
    target: Vec3::ZERO,
    ..Camera3::DEFAULT
};

/// [`planar_once_frame`]'s pixels: the floor by itself, under one shadow and
/// under both. `false` where `read` gives none.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn check_planar_once(
    size: (u32, u32),
    mut read: impl FnMut(u32, u32) -> Option<Color>,
) -> Result<bool, &'static str> {
    let mut seen = [0u8; 3];
    for (seen, x) in seen.iter_mut().zip([1.5, 0.5, 0.0]) {
        let screen = Vec2::new(size.0 as f32, size.1 as f32);
        let at = PLANAR_ONCE_CAMERA.world_to_screen(Vec3::new(x, 0.0, 0.25), screen);
        let at = at.ok_or("planar shadows: a probe is off the picture")?;
        let Some(c) = read(at.x as u32, at.y as u32) else {
            return Ok(false);
        };
        *seen = c.g;
    }
    let [lit, one, both] = seen;
    if lit < 190 {
        return Err("planar shadows: the floor is not lit beside them");
    }
    if !(80..=125).contains(&one) {
        return Err("planar shadows: one shadow doesn't darken the floor by half");
    }
    if one.abs_diff(both) > 3 {
        return Err("planar shadows: the overlap is not as dark as one shadow");
    }
    Ok(true)
}

/// [`linear_blend_frame`]'s pixels against [`LINEAR_BLEND_PROBES`], within
/// 1/255 (3 for a scene of 32 bits, whose writes are cut to 5 or 6 bits and
/// an exponent); `false` where `read` gives none.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn check_linear_blend(
    post: Option<trino_core::ScenePrecision>,
    mut read: impl FnMut(u32, u32) -> Option<Color>,
) -> Result<bool, &'static str> {
    let by = match post {
        Some(trino_core::ScenePrecision::Bits32) => 3,
        _ => 1,
    };
    for (x, y, want, why) in LINEAR_BLEND_PROBES {
        let Some(got) = read(x, y) else {
            return Ok(false);
        };
        let far = |a: u8, b: u8| a.abs_diff(b) > by;
        if far(got.r, want.r) || far(got.g, want.g) || far(got.b, want.b) {
            return Err(why);
        }
    }
    Ok(true)
}

/// Where [`linear_blend_frame`] shows what: a panel, an additive pane and a
/// pane in linear light, and the same panel in encoded values.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub const LINEAR_BLEND_PROBES: [(u32, u32, Color, &str); 4] = [
    (
        40,
        40,
        Color::rgb(88, 72, 48),
        "linear blend: the panel is not the linear mix",
    ),
    (
        120,
        40,
        Color::rgb(88, 73, 50),
        "linear blend: the additive pane is not the linear sum",
    ),
    (
        200,
        40,
        Color::rgb(88, 72, 48),
        "linear blend: the pane is not the linear mix",
    ),
    (
        40,
        120,
        Color::rgb(43, 39, 48),
        "linear blend: the panel after the switch is not the encoded mix",
    ),
];

/// The frame the step and the browsers' harness read. Two panes of 3D
/// fill 80-pixel columns of the top 80 lines, the panels sit beside them.
/// `post`: through a post stack that changes nothing, whose scene then holds
/// linear light; the numbers are the same.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn linear_blend_frame(renderer: &mut dyn Renderer, post: Option<trino_core::ScenePrecision>) {
    use trino_core::lit::LinearBlend;
    use trino_core::{Blend, DynVertex, DynamicMesh};
    let caps = *renderer.caps();
    let (w, h) = (caps.screen_width as f32, caps.screen_height as f32);
    let warm = Color::rgba(255, 210, 63, 23);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -2.0),
        target: Vec3::ZERO,
        ..Camera3::DEFAULT
    };
    renderer.begin_frame(Color::rgb(22, 22, 46));
    let post = post.map(|precision| trino_core::PostSettings {
        precision,
        ..trino_core::PostSettings::DEFAULT
    });
    renderer.set_post(post.as_ref());
    renderer.set_camera(&camera);
    renderer.set_linear_blend(Some(&LinearBlend::ALL));
    // Screen pixels to the plane 2 m ahead, by the engine's own projection.
    let size = Vec2::new(w, h);
    let at = |x: f32, y: f32| camera.world_to_screen(Vec3::new(x, y, 0.0), size);
    let (Some(o), Some(e)) = (at(0.0, 0.0), at(0.5, 0.5)) else {
        return;
    };
    let (sx, sy) = ((e.x - o.x) * 2.0, (e.y - o.y) * 2.0);
    for (i, blend) in [Blend::Add, Blend::Alpha].into_iter().enumerate() {
        let left = 80.0 * (i + 1) as f32;
        let quad = [(0.0, 0.0), (80.0, 0.0), (80.0, 80.0), (0.0, 80.0)].map(|(x, y)| {
            DynVertex::new(
                Vec3::new((left + x - o.x) / sx, (y - o.y) / sy, 0.0),
                Vec3::new(0.0, 0.0, -1.0),
                warm,
            )
        });
        renderer.draw_mesh(
            &DynamicMesh::new(&quad, &[0, 2, 1, 0, 3, 2]),
            &trino_core::Mat34::IDENTITY,
            &ModelParams {
                double_sided: true,
                shading: trino_core::Shading::Unlit,
                blend,
                ..ModelParams::DEFAULT
            },
        );
    }
    renderer.fill_rect(Rect::new(0.0, 0.0, 80.0, 80.0), warm);
    renderer.set_linear_blend(None);
    renderer.fill_rect(Rect::new(0.0, 80.0, 80.0, 80.0), warm);
    renderer.end_frame();
}

/// What the `render target` step saw.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TargetProbe {
    /// The target's picture showed on the screen, through a sprite and a
    /// textured quad, and stayed there a frame it wasn't drawn.
    Probed,
    /// It drew (the counters say so); no `read_pixel` here (the
    /// browsers).
    Skipped,
    /// The target draws into no texture (`Caps::max_target_texels` 0) and
    /// `begin_target` said so.
    NoneHere,
}

/// The step's 64×32 target.
pub const SELFTEST_TARGET: trino_core::RenderTarget =
    trino_core::RenderTarget::new("targets/selftest", 64, 32);

/// Render targets ([`Renderer::begin_target`], Bongo-Kart #184). Where the
/// target draws them (the PC, the Web): a 64×32 target cleared blue gets a
/// red rectangle on its left and a green 3D quad, projected to its size, on
/// its right; the screen then shows it as a sprite at twice its size and on
/// a textured quad. The probes read each color in both, then again in a
/// frame that doesn't draw the target (it keeps its picture), and an
/// oversized target is refused. The consoles and the PC's console profiles
/// draw none (`Caps::max_target_texels` 0): `begin_target` must refuse.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn render_target(renderer: &mut dyn Renderer) -> Result<TargetProbe, &'static str> {
    if renderer.caps().max_target_texels == 0 {
        renderer.begin_frame(Color::BLACK);
        let taken = renderer.begin_target(&SELFTEST_TARGET, Color::BLACK);
        renderer.end_target();
        renderer.end_frame();
        return if taken {
            Err("render target: a target without targets took one")
        } else {
            Ok(TargetProbe::NoneHere)
        };
    }
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    return render_target_probe(renderer);
    #[cfg(any(target_os = "none", target_os = "horizon"))]
    Err("render target: a console draws targets but has no probe yet")
}

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
fn render_target_probe(renderer: &mut dyn Renderer) -> Result<TargetProbe, &'static str> {
    use trino_core::{DynVertex, DynamicMesh, Mat34};
    let caps = *renderer.caps();
    let t = SELFTEST_TARGET;
    let (tw, th) = (t.width as f32, t.height as f32);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -2.0),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let view = camera.view();
    let half = camera.fov_y * 0.5;
    let cot = cos(half) / sin(half);
    // Where a point at z = 0 lands on a `w × h` picture.
    let project = |x: f32, y: f32, w: f32, h: f32| {
        let v = view.transform_point(Vec3::new(x, y, 0.0));
        let focal = cot * h * 0.5;
        (w * 0.5 + v.x * focal / v.z, h * 0.5 - v.y * focal / v.z)
    };
    let n = Vec3::new(0.0, 0.0, -1.0);
    // The quad from x0..x1, y -0.5..0.5, UVs over the whole texture.
    let quad = |x0: f32, x1: f32, c: Color| {
        [
            (x0, 0.5, 0.0, 0.0),
            (x1, 0.5, 1.0, 0.0),
            (x1, -0.5, 1.0, 1.0),
            (x0, -0.5, 0.0, 1.0),
        ]
        .map(|(x, y, u, v)| DynVertex {
            uv: Vec2::new(u, v),
            ..DynVertex::new(Vec3::new(x, y, 0.0), n, c)
        })
    };
    let tris = [0u16, 1, 2, 0, 2, 3];
    let unlit = ModelParams {
        shading: Shading::Unlit,
        double_sided: true,
        ..ModelParams::DEFAULT
    };
    let (red, green, blue) = (
        Color::rgb(230, 30, 30),
        Color::rgb(30, 230, 30),
        Color::rgb(30, 30, 230),
    );
    let (sw, sh) = (caps.screen_width as f32, caps.screen_height as f32);
    let at = Vec2::new(8.0, 8.0);
    let screen_quad = (0.2f32, 1.0f32);
    // Probes in target pixels: the red rectangle, the green quad, the blue
    // clear.
    let green_at = project(0.6, 0.0, tw, th);
    let inside = [(10.0, 16.0), green_at, (tw - 4.0, 3.0)];
    let want = [red, green, blue];
    let mut seen = [[Color::BLACK; 3]; 3];
    let mut stats = [trino_core::FrameStats::default(); 2];
    let mut read = true;
    for (pass, stat) in stats.iter_mut().enumerate() {
        // Several identical frames: the picture of the last one is read.
        for _ in 0..3 {
            renderer.begin_frame(Color::BLACK);
            if pass == 0 {
                if renderer.begin_target(&t.sized(4096, 4096), blue) {
                    return Err("render target: an oversized target was taken");
                }
                if !renderer.begin_target(&t, blue) {
                    return Err("render target: begin_target refused a target that fits");
                }
                renderer.set_camera(&camera);
                renderer.set_light(&DEFAULT_LIGHT);
                renderer.fill_rect(
                    Rect {
                        pos: Vec2::ZERO,
                        size: Vec2::new(24.0, th),
                    },
                    red,
                );
                let q = quad(0.2, 1.0, green);
                renderer.draw_mesh(&DynamicMesh::new(&q, &tris), &Mat34::IDENTITY, &unlit);
                renderer.end_target();
            }
            renderer.set_camera(&camera);
            renderer.set_light(&DEFAULT_LIGHT);
            let q = quad(screen_quad.0, screen_quad.1, Color::WHITE);
            renderer.draw_mesh(
                &DynamicMesh::new(&q, &tris).textured(t.sprite),
                &Mat34::IDENTITY,
                &unlit,
            );
            renderer.draw_sprite(
                t.sprite,
                at,
                &SpriteParams {
                    scale: Vec2::new(2.0, 2.0),
                    ..SpriteParams::DEFAULT
                },
            );
            renderer.end_frame();
        }
        *stat = renderer.stats();
        for (k, &(x, y)) in inside.iter().enumerate() {
            // The sprite at twice the size, and the quad's UV (x/w, y/h).
            let sprite = (at.x + 2.0 * x, at.y + 2.0 * y);
            let (u, v) = (x / tw, y / th);
            let quad_at = project(
                screen_quad.0 + (screen_quad.1 - screen_quad.0) * u,
                0.5 - v,
                sw,
                sh,
            );
            let probe = |p: (f32, f32)| (p.0 as u32, p.1 as u32);
            for (row, p) in [(pass, sprite), (2, quad_at)] {
                if row == 2 && pass == 1 {
                    continue;
                }
                let (px, py) = probe(p);
                match renderer.read_pixel(px, py) {
                    Some(c) => seen[row][k] = c,
                    None => read = false,
                }
            }
        }
    }
    let counts = stats.map(|s| (s.targets, s.targets_rejected));
    if counts != [(1, 1), (0, 0)] {
        return Err("render target: not one target and one refusal, then none");
    }
    if !read {
        return Ok(TargetProbe::Skipped);
    }
    let is = |c: Color, want: Color| {
        let close = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 48;
        close(c.r, want.r) && close(c.g, want.g) && close(c.b, want.b)
    };
    if !seen[0].iter().zip(&want).all(|(c, w)| is(*c, *w)) {
        return Err("render target: the sprite doesn't show the target's picture");
    }
    if !seen[2].iter().zip(&want).all(|(c, w)| is(*c, *w)) {
        return Err("render target: the textured quad doesn't show the target's picture");
    }
    if !seen[1].iter().zip(&want).all(|(c, w)| is(*c, *w)) {
        return Err("render target: the target lost its picture in a frame that didn't draw it");
    }
    Ok(TargetProbe::Probed)
}

/// A 32×32 one-texel black and white checker with `mipmaps = true`
/// (Bongo-Kart #178).
pub const MIPS_CHECKER: SpriteId = SpriteId::from_path("sprites/selftest_mips");

/// What the `mipmaps` step saw.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MipProbe {
    /// The minified checker read its mean light everywhere.
    Probed,
    /// It drew; no `read_pixel` here (the browsers).
    Skipped,
    /// The target samples level 0 only (`Caps::mipmaps` off: the consoles
    /// and the PC's console profiles): nothing to probe.
    LevelZero,
}

/// Mipmap chains ([`trino_core::mip`], Bongo-Kart #178): the card textured
/// with a one-texel checker, drawn about 12 pixels wide so each pixel
/// covers ~2.7 texels. With the chain every probe reads the checker's mean
/// light, sRGB 188 (made in linear light); level 0 alone would alias to
/// anything between black and white. Only where [`Caps::mipmaps`] is on
/// (the PC's native profile, the Web): the consoles keep level 0 and draw
/// what they always drew.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn mipmaps(renderer: &mut dyn Renderer) -> Result<MipProbe, &'static str> {
    let caps = *renderer.caps();
    // No console samples mipmaps: the constant leaves the probe out of theirs.
    if !caps.mipmaps || cfg!(any(target_os = "none", target_os = "horizon")) {
        return Ok(MipProbe::LevelZero);
    }
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -1.2),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let half = camera.fov_y * 0.5;
    let focal = cos(half) / sin(half) * screen.y * 0.5;
    // 12 pixels across at 1.2 m.
    let scale = 12.0 * 1.2 / focal;
    let params = ModelParams {
        shading: Shading::Unlit,
        texture: Some(MIPS_CHECKER),
        filter: TexFilter::Bilinear,
        ..ModelParams::DEFAULT
    };
    let at = Transform3 {
        scale: Vec3::new(scale, scale, scale),
        ..Transform3::default()
    };
    // Several identical frames, like every step.
    for _ in 0..3 {
        renderer.begin_frame(Color::BLACK);
        renderer.set_camera(&camera);
        renderer.set_light(&DEFAULT_LIGHT);
        renderer.draw_model(CARD, &at, Material::VertexLit, &params);
        renderer.end_frame();
    }
    // The card's middle: 3×3 probes a pixel and a half apart.
    let (cx, cy) = (screen.x * 0.5, screen.y * 0.5);
    for dy in [-1.5f32, 0.0, 1.5] {
        for dx in [-1.5f32, 0.0, 1.5] {
            let Some(c) = renderer.read_pixel((cx + dx) as u32, (cy + dy) as u32) else {
                return Ok(MipProbe::Skipped);
            };
            let near = |v: u8| (v as i32 - 188).abs() <= 28;
            if !(near(c.r) && near(c.g) && near(c.b)) {
                return Err("mipmaps: the far checker is not its mean light");
            }
        }
    }
    Ok(MipProbe::Probed)
}

/// One draw of a [`probe_frames`] frame.
#[derive(Clone, Copy)]
pub(crate) struct ProbeDraw<'a> {
    pub(crate) model: ModelId,
    pub(crate) at: &'a Transform3,
    pub(crate) params: &'a ModelParams,
}

/// The frame [`probe_frames`] draws: camera, light and post settings.
pub(crate) struct ProbeScene<'a> {
    pub(crate) camera: Camera3,
    pub(crate) light: &'a Light,
    pub(crate) post: Option<&'a trino_core::PostSettings>,
}

/// Draw `draws` in `scene` three times (the consoles' pipelines settle),
/// half a second into the frame's clock (what a scrolling texture reads),
/// then read `probes` into `out`; false where `read_pixel` is unsupported.
/// Every pixel-probing step of #178–#181 shares it: on the base N64 the
/// self-test's code is heap, and a closure per step inlined its own copy
/// of this loop at every call (`additive` alone took 6.4 KB).
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub(crate) fn probe_frames(
    renderer: &mut dyn Renderer,
    scene: &ProbeScene<'_>,
    draws: &[ProbeDraw<'_>],
    probes: &[(f32, f32)],
    out: &mut [Color],
) -> bool {
    for _ in 0..3 {
        renderer.begin_frame(Color::BLACK);
        renderer.set_camera(&scene.camera);
        renderer.set_light(scene.light);
        renderer.set_water(0.5, &[]);
        if scene.post.is_some() {
            renderer.set_post(scene.post);
        }
        for d in draws {
            renderer.draw_model(d.model, d.at, Material::VertexLit, d.params);
        }
        renderer.end_frame();
    }
    for (o, &(x, y)) in out.iter_mut().zip(probes) {
        match renderer.read_pixel(x as u32, y as u32) {
            Some(c) => *o = c,
            None => return false,
        }
    }
    true
}

/// An unlit, point-sampled gray: the probe steps' flat surfaces.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn flat_gray(v: u8, blend: Blend) -> ModelParams {
    ModelParams {
        shading: Shading::Unlit,
        tint: Color::rgb(v, v, v),
        filter: TexFilter::Point,
        blend,
        ..ModelParams::DEFAULT
    }
}

/// The camera the probe steps share: 1.2 m in front of the origin, 60°.
pub(crate) fn probe_camera() -> Camera3 {
    Camera3 {
        eye: Vec3::new(0.0, 0.0, -1.2),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    }
}

/// Additive draws ([`Blend::Add`](trino_core::Blend::Add), Bongo-Kart
/// #179, ADR 0043 §2): the card, dimmed, in front of a big dim backdrop
/// card. Three frames read the same four probes (one per quadrant of the
/// small card): the backdrop alone, the card alone over black, then the
/// card added over the backdrop — which must read their sum. Dim on
/// purpose: the N64's blender wraps a sum past white. The card leaves the
/// RSP and the PICA200 (their rules) and its triangles take each target's
/// additive mode (the RDP's blender, `GPU_BLEND_ADD`, a wgpu blend state).
/// `Ok(false)` where `read_pixel` is unsupported.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn additive(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let scene = ProbeScene {
        camera: probe_camera(),
        light: &DEFAULT_LIGHT,
        post: None,
    };
    let half = scene.camera.fov_y * 0.5;
    let focal = cos(half) / sin(half) * screen.y * 0.5;
    let px = 80.0;
    let card = Transform3 {
        scale: Vec3::new(px * 1.2 / focal, px * 1.2 / focal, 1.0),
        ..Transform3::default()
    };
    let back = Transform3 {
        position: Vec3::new(0.0, 0.0, 1.0),
        scale: Vec3::new(screen.x * 2.2 / focal, screen.x * 2.2 / focal, 1.0),
        ..Transform3::default()
    };
    let (back_p, card_p, add_p) = (
        flat_gray(60, Blend::Alpha),
        flat_gray(110, Blend::Alpha),
        flat_gray(110, Blend::Add),
    );
    let backdrop = ProbeDraw {
        model: CARD,
        at: &back,
        params: &back_p,
    };
    let plain = ProbeDraw {
        model: CARD,
        at: &card,
        params: &card_p,
    };
    let added = ProbeDraw {
        params: &add_p,
        ..plain
    };
    let (cx, cy) = (screen.x * 0.5, screen.y * 0.5);
    let q = px * 0.25;
    let probes = [
        (cx - q, cy - q),
        (cx + q, cy - q),
        (cx - q, cy + q),
        (cx + q, cy + q),
    ];
    let mut bg = [Color::BLACK; 4];
    if !probe_frames(renderer, &scene, &[backdrop], &probes, &mut bg) {
        return Ok(false);
    }
    let (mut card_alone, mut sum, mut opaque) =
        ([Color::BLACK; 4], [Color::BLACK; 4], [Color::BLACK; 4]);
    probe_frames(renderer, &scene, &[plain], &probes, &mut card_alone);
    probe_frames(renderer, &scene, &[backdrop, added], &probes, &mut sum);
    probe_frames(renderer, &scene, &[backdrop, plain], &probes, &mut opaque);
    // The N64's 16-bit framebuffer quantizes and dithers each term.
    let tol = 20;
    let near = |a: u8, b: i32| (a as i32 - b).abs() <= tol;
    for k in 0..4 {
        let (b, c, s, o) = (bg[k], card_alone[k], sum[k], opaque[k]);
        let want = |x: u8, y: u8| (x as i32 + y as i32).min(255);
        if !(near(s.r, want(b.r, c.r)) && near(s.g, want(b.g, c.g)) && near(s.b, want(b.b, c.b))) {
            return Err("additive: the card is not the backdrop plus its light");
        }
        if !(near(o.r, c.r as i32) && near(o.g, c.g as i32) && near(o.b, c.b as i32)) {
            return Err("additive: the plain card does not cover the backdrop");
        }
    }
    // Something to add: the backdrop shows under the probes.
    if bg
        .iter()
        .all(|c| c.r as u32 + c.g as u32 + c.b as u32 <= 3 * tol as u32)
    {
        return Err("additive: the backdrop is black under the probes");
    }
    Ok(true)
}

/// Scrolling, clamped and coplanar draws (issue #186, ADR 0066) through the
/// target's own renderer. A card of four colored quadrants half a repeat on
/// shows each quadrant where its neighbor was, along u and along v; clamped,
/// its far edge goes on instead. Each is drawn plain (the N64's RSP) and as a
/// decal (the CPU T&L everywhere but on the PC's GPU path). Then a mark in the
/// very plane of a floor seen at a low angle, 8 m away: no probe on it may
/// show the floor. `Ok(false)` where `read_pixel` is unsupported.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn scroll_clamp_decal(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    use trino_core::{DrawFlags, UvScroll};
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let mut scene = ProbeScene {
        camera: probe_camera(),
        light: &DEFAULT_LIGHT,
        post: None,
    };
    let half = scene.camera.fov_y * 0.5;
    let px = 80.0;
    let size = px * 1.2 / (cos(half) / sin(half) * screen.y * 0.5);
    let card = Transform3 {
        scale: Vec3::new(size, size, 1.0),
        ..Transform3::default()
    };
    let (cx, cy, q) = (screen.x * 0.5, screen.y * 0.5, px * 0.25);
    let quarters = [
        (cx - q, cy - q),
        (cx + q, cy - q),
        (cx - q, cy + q),
        (cx + q, cy + q),
    ];
    let mut params = flat_gray(255, Blend::Alpha);
    let mut still = [Color::BLACK; 4];
    let same = |a: Color, b: Color| {
        let near = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 24;
        near(a.r, b.r) && near(a.g, b.g) && near(a.b, b.b)
    };
    // One repeat a second, half a second in: which quadrant each probe shows.
    let cases = [
        (UvScroll::NONE, DrawFlags::NONE, [0usize, 1, 2, 3]),
        (UvScroll::new(1.0, 0.0), DrawFlags::NONE, [1, 0, 3, 2]),
        (UvScroll::new(0.0, 1.0), DrawFlags::NONE, [2, 3, 0, 1]),
        (UvScroll::new(1.0, 0.0), DrawFlags::CLAMP, [1, 1, 3, 3]),
    ];
    for path in [DrawFlags::NONE, DrawFlags::DECAL] {
        for (k, (scroll, flags, from)) in cases.into_iter().enumerate() {
            params.uv_scroll = scroll;
            params.flags = flags.with(path);
            let mut seen = [Color::BLACK; 4];
            let draw = ProbeDraw {
                model: CARD,
                at: &card,
                params: &params,
            };
            if !probe_frames(renderer, &scene, &[draw], &quarters, &mut seen) {
                return Ok(false);
            }
            if k == 0 {
                still = seen;
                if same(seen[0], seen[1]) || same(seen[0], seen[2]) {
                    return Err("scroll: the card's quadrants look the same");
                }
                continue;
            }
            for (got, from) in seen.into_iter().zip(from) {
                if !same(got, still[from]) {
                    return Err(if k == 3 {
                        "clamp: the texture did not stop at its edge"
                    } else {
                        "scroll: the texture is not half a repeat on"
                    });
                }
            }
        }
    }

    // The floor is dim, the mark is not.
    scene.camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -8.0),
        ..Camera3::DEFAULT
    };
    let turn = 1.25;
    let floor = Transform3 {
        rotation: Vec3::new(turn, 0.0, 0.0),
        scale: Vec3::new(7.0, 7.0, 1.0),
        ..Transform3::default()
    };
    let mark = Transform3 {
        scale: Vec3::new(2.3, 2.3, 1.0),
        ..floor
    };
    let mut probes = [(0.0, 0.0); 16];
    for (k, p) in probes.iter_mut().enumerate() {
        // Off the seams between the quadrants.
        let (x, y) = ((k % 4) as f32 * 0.55 - 0.85, (k / 4) as f32 * 0.55 - 0.85);
        let at = Vec3::new(x, y * cos(turn), y * sin(turn));
        let Some(at) = scene.camera.world_to_screen(at, screen) else {
            return Err("decal: the mark projects behind the camera");
        };
        *p = (at.x, at.y);
    }
    let dim = flat_gray(40, Blend::Alpha);
    params.uv_scroll = UvScroll::NONE;
    params.flags = DrawFlags::DECAL;
    let draw = |at, params| ProbeDraw {
        model: CARD,
        at,
        params,
    };
    // In either order: the depth decides.
    for draws in [
        [draw(&mark, &params), draw(&floor, &dim)],
        [draw(&floor, &dim), draw(&mark, &params)],
    ] {
        let mut seen = [Color::BLACK; 16];
        probe_frames(renderer, &scene, &draws, &probes, &mut seen);
        if !seen.into_iter().all(card_lit) {
            return Err("decal: the floor shows through a mark in its plane");
        }
    }
    Ok(true)
}

/// Does a probed pixel show the card (its quadrants are red, green, blue
/// and white over a black frame)?
fn card_lit(c: Color) -> bool {
    c.r as u32 + c.g as u32 + c.b as u32 > 150
}

/// The camera's roll, near plane and `world_to_screen` (issue #193, ADR
/// 0054), on the picture. A thin bar 4 m ahead: level, its two ends share a
/// row; banked by 2 degrees ([`Camera3::rolled`]) the right end rises and
/// the bar follows `world_to_screen` to each end, leaving the level rows.
/// A card's side edges, projected by `world_to_screen`, are where the card
/// stops. A near plane of 0.3 clips a card 0.2 m ahead (the default plane
/// draws it) and keeps a nearer card in front of a farther one. The N64's
/// RSP takes the rolled draws and leaves the other near plane to the CPU
/// T&L ([`trino_core::RspReject::CustomNear`]); the 3DS and the PC take
/// them on their GPUs. `Ok(false)` where `read_pixel` is unsupported.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn camera(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let level = Camera3 {
        eye: Vec3::new(0.0, 0.0, -4.0),
        ..Camera3::DEFAULT
    };
    let banked = level.rolled(2.0 * core::f32::consts::PI / 180.0);
    let white = flat_gray(255, Blend::Alpha);
    let mut seen = [Color::BLACK; 4];
    let mut ends = [Color::BLACK; 2];

    // The roll: a bar 6 m wide and 8 cm tall, its ends at x = -2.2 and 2.2.
    let bar_at = Transform3 {
        scale: Vec3::new(6.0, 0.08, 1.0),
        ..Transform3::default()
    };
    let bar = [ProbeDraw {
        model: CARD,
        at: &bar_at,
        params: &white,
    }];
    let mut rows = [(0.0f32, 0.0f32); 4];
    for (k, x) in [-2.2f32, 2.2].into_iter().enumerate() {
        let end = Vec3::new(x, 0.0, 0.0);
        let (a, b) = (
            level.world_to_screen(end, screen),
            banked.world_to_screen(end, screen),
        );
        let (Some(a), Some(b)) = (a, b) else {
            return Err("camera: a bar end projects behind the camera");
        };
        rows[k] = (b.x, b.y);
        rows[2 + k] = (a.x, a.y);
    }
    // Level: one row. Banked: the right end (k = 1) is higher by at least
    // a few pixels (2.2 m each way, 2 degrees, at a 4 m depth).
    if rows[2].1 != rows[3].1 || rows[1].1 + 4.0 > rows[0].1 {
        return Err("camera: the roll does not tilt the projected bar");
    }
    let scene = |camera: Camera3| ProbeScene {
        camera,
        light: &DEFAULT_LIGHT,
        post: None,
    };
    if !probe_frames(renderer, &scene(level), &bar, &rows[2..], &mut ends) {
        return Ok(false);
    }
    if !(card_lit(ends[0]) && card_lit(ends[1])) {
        return Err("camera: the level bar is missing at its ends");
    }
    probe_frames(renderer, &scene(banked), &bar, &rows, &mut seen);
    if !(card_lit(seen[0]) && card_lit(seen[1])) {
        return Err("camera: the banked bar does not reach its projected ends");
    }
    if card_lit(seen[2]) || card_lit(seen[3]) {
        return Err("camera: the banked bar still covers the level rows");
    }

    // `world_to_screen`: a 0.6 m card at (0.7, -0.4), its side edges.
    let card_at = Transform3 {
        position: Vec3::new(0.7, -0.4, 0.0),
        scale: Vec3::new(0.6, 0.6, 1.0),
        ..Transform3::default()
    };
    let card = [ProbeDraw {
        model: CARD,
        at: &card_at,
        params: &white,
    }];
    let side = |dx: f32| banked.world_to_screen(Vec3::new(0.7 + dx, -0.4, 0.0), screen);
    let (Some(l), Some(r)) = (side(-0.3), side(0.3)) else {
        return Err("camera: a card edge projects behind the camera");
    };
    let probes = [
        (l.x + 3.0, l.y),
        (r.x - 3.0, r.y),
        (l.x - 3.0, l.y),
        (r.x + 3.0, r.y),
    ];
    probe_frames(renderer, &scene(banked), &card, &probes, &mut seen);
    if !(card_lit(seen[0]) && card_lit(seen[1])) {
        return Err("camera: the card does not reach its projected edges");
    }
    if card_lit(seen[2]) || card_lit(seen[3]) {
        return Err("camera: the card spills past its projected edges");
    }

    // The near plane: a card 0.2 m ahead of the eye.
    let close_at = Transform3 {
        position: Vec3::new(0.0, 0.0, -3.8),
        scale: Vec3::new(0.2, 0.2, 1.0),
        ..Transform3::default()
    };
    let close = [ProbeDraw {
        model: CARD,
        at: &close_at,
        params: &white,
    }];
    let mid = [(screen.x * 0.5 + 8.0, screen.y * 0.5 + 8.0)];
    let mut got = [Color::BLACK; 1];
    probe_frames(renderer, &scene(level), &close, &mid, &mut got);
    if !card_lit(got[0]) {
        return Err("camera: the default near plane clips a card 0.2 m ahead");
    }
    let far_plane = Camera3 { near: 0.3, ..level };
    probe_frames(renderer, &scene(far_plane), &close, &mid, &mut got);
    if card_lit(got[0]) {
        return Err("camera: a near plane of 0.3 draws a card 0.2 m ahead");
    }
    // The z-buffer under that plane: a nearer card hides a farther one
    // drawn after it.
    let front_at = Transform3 {
        position: Vec3::new(0.0, 0.0, -2.0),
        scale: Vec3::new(1.0, 1.0, 1.0),
        ..Transform3::default()
    };
    let back_at = Transform3 {
        scale: Vec3::new(4.0, 4.0, 1.0),
        ..Transform3::default()
    };
    let dim = flat_gray(70, Blend::Alpha);
    let front = ProbeDraw {
        model: CARD,
        at: &front_at,
        params: &white,
    };
    let back = ProbeDraw {
        model: CARD,
        at: &back_at,
        params: &dim,
    };
    let (mut alone, mut both) = ([Color::BLACK; 1], [Color::BLACK; 1]);
    let p = [(screen.x * 0.5 + 12.0, screen.y * 0.5 - 12.0)];
    probe_frames(renderer, &scene(far_plane), &[front], &p, &mut alone);
    probe_frames(renderer, &scene(far_plane), &[front, back], &p, &mut both);
    let sum = |c: Color| c.r as i32 + c.g as i32 + c.b as i32;
    if (sum(alone[0]) - sum(both[0])).abs() > 40 || sum(alone[0]) < 150 {
        return Err("camera: a farther card shows through a nearer one");
    }
    Ok(true)
}

/// A two-color ambient and a rim light ([`Light::ground`], [`Light::rim`],
/// Bongo-Kart #181, ADR 0043 §3) on the shadows step's green ball. Under
/// full ambient, a white sky and a black ground: its top reads brighter
/// than its middle and its middle than its bottom, the middle about half
/// of the plain ambient's. With no ambient and the sun behind it, a rim
/// light leaves its middle dark and lights its edge. The N64's RSP and the
/// 3DS's PICA200 leave these draws to the CPU T&L; the PC's GPU T&L
/// evaluates the same terms. `Ok(false)` where `read_pixel` is unsupported.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn light_terms(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let camera = probe_camera();
    let half = camera.fov_y * 0.5;
    let focal = cos(half) / sin(half) * screen.y * 0.5;
    // The ball's radius on the picture, about.
    let r = 0.35 * focal / 1.2;
    let (cx, cy) = (screen.x * 0.5, screen.y * 0.5);
    let lit = ModelParams {
        shading: Shading::Gouraud,
        ..ModelParams::DEFAULT
    };
    let at = Transform3::default();
    let ball = [ProbeDraw {
        model: SHADOW_BALL,
        at: &at,
        params: &lit,
    }];
    let vertical = [(cx, cy - 0.55 * r), (cx, cy), (cx, cy + 0.55 * r)];
    let across = [(cx, cy), (cx + 0.8 * r, cy), (cx - 0.8 * r, cy)];
    let flat = Light {
        ambient: 1.0,
        ..DEFAULT_LIGHT
    };
    let sky = Light {
        ground: Some(Color::BLACK),
        ..flat
    };
    // The sun travels toward the camera: the faces it sees are unlit.
    let dark = Light {
        ambient: 0.0,
        dir: Vec3::new(0.0, 0.0, -1.0),
        ..DEFAULT_LIGHT
    };
    let rim = Light {
        rim: trino_core::Rim {
            color: Color::WHITE,
            strength: 2.0,
        },
        ..dark
    };
    // Each probe's r + g + b under each light.
    let mut sums = [[0i32; 3]; 4];
    for (i, (light, probes)) in [
        (&flat, &vertical),
        (&sky, &vertical),
        (&dark, &across),
        (&rim, &across),
    ]
    .into_iter()
    .enumerate()
    {
        let scene = ProbeScene {
            camera,
            light,
            post: None,
        };
        let mut c = [Color::BLACK; 3];
        if !probe_frames(renderer, &scene, &ball, probes, &mut c) {
            return Ok(false);
        }
        for (o, c) in sums[i].iter_mut().zip(c) {
            *o = c.r as i32 + c.g as i32 + c.b as i32;
        }
    }
    renderer.begin_frame(Color::BLACK);
    renderer.set_light(&DEFAULT_LIGHT);
    renderer.end_frame();
    let [base, hemi, unlit, edge] = sums;
    let [top, middle, bottom] = hemi;
    if base[1] < 150 {
        return Err("light terms: the ball is not under the probes");
    }
    if !(top > middle + 30 && middle > bottom + 30) {
        return Err("light terms: the sky and the ground don't follow the normal");
    }
    if (middle * 2 - base[1]).abs() > base[1] / 4 {
        return Err("light terms: the ball's middle is not half sky, half ground");
    }
    if unlit.iter().any(|&s| s > 45) {
        return Err("light terms: the ball is lit without the rim");
    }
    let [center, right, left] = edge;
    if center > 70 || right < center + 60 || left < center + 60 {
        return Err("light terms: the rim doesn't light the ball's edges alone");
    }
    Ok(true)
}

/// Two LUTs mixed ([`trino_core::PostSettings::grading_to`], Bongo-Kart
/// #181): the post step's card graded through `luts/selftest`, through
/// `luts/dusk`, then through the first mixed halfway toward the second. On
/// the Full tier the mix reads the mean of the two gradings; the Baked tier
/// (the consoles, the PC's console profiles) draws the card its bake graded
/// whatever the post settings say. `Ok(false)` without `read_pixel`.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn lut_mix(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    use trino_core::{PostSettings, PostTier};
    let caps = *renderer.caps();
    let mut camera = probe_camera();
    camera.eye = Vec3::new(0.0, 0.0, -1.5);
    let unlit = ModelParams {
        double_sided: true,
        ..flat_gray(255, Blend::Alpha)
    };
    let at = Transform3::default();
    let card = [ProbeDraw {
        model: POST_CARD,
        at: &at,
        params: &unlit,
    }];
    let probe = [(
        caps.screen_width as f32 * 0.5,
        caps.screen_height as f32 * 0.5,
    )];
    let a = PostSettings {
        grading: Some(POST_LUT),
        ..PostSettings::DEFAULT
    };
    let b = PostSettings {
        grading: Some(POST_LUT_DUSK),
        ..PostSettings::DEFAULT
    };
    let mixed = PostSettings {
        grading_to: Some(POST_LUT_DUSK),
        grading_mix: 0.5,
        ..a
    };
    let mut got = [Color::BLACK; 3];
    for (o, post) in got.iter_mut().zip([&a, &b, &mixed]) {
        let scene = ProbeScene {
            camera,
            light: &DEFAULT_LIGHT,
            post: Some(post),
        };
        if !probe_frames(renderer, &scene, &card, &probe, core::slice::from_mut(o)) {
            return Ok(false);
        }
    }
    renderer.begin_frame(Color::BLACK);
    renderer.end_frame();
    let [ga, gb, gm] = got;
    let near = |x: u8, want: i32| (x as i32 - want).abs() <= 10;
    let mean = |x: u8, y: u8| (x as i32 + y as i32) / 2;
    if caps.post_tier == PostTier::Full {
        let apart =
            ga.r.abs_diff(gb.r) as u32 + ga.g.abs_diff(gb.g) as u32 + ga.b.abs_diff(gb.b) as u32;
        if apart < 60 {
            return Err("lut mix: the two LUTs grade alike");
        }
        if !(near(gm.r, mean(ga.r, gb.r))
            && near(gm.g, mean(ga.g, gb.g))
            && near(gm.b, mean(ga.b, gb.b)))
        {
            return Err("lut mix: the mix is not halfway between the gradings");
        }
    } else if !(near(gm.r, ga.r as i32) && near(gm.g, ga.g as i32) && near(gm.b, ga.b as i32)) {
        return Err("lut mix: a baked tier changed the card with the post settings");
    }
    Ok(true)
}

/// The AO probe panel, with ambient occlusion baked into its vertex colors.
pub const AO_PANEL: ModelId = ModelId::from_path("models/selftest_ao");
/// The same file baked without it.
pub const AO_PANEL_RAW: ModelId = ModelId::from_path("models/selftest_ao_raw");

/// Baked ambient occlusion ([`trino_core::ao`], the consoles' tier): the
/// white panel between two fins, unlit, baked with `ao` and without. With
/// it the panel is darker next to the fins and as white as without in its
/// middle, on every target — the occlusion is plain vertex color, drawn by
/// the RSP, the PICA200 or the PC alike. `Ok(false)` where `read_pixel`
/// is unsupported.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn ambient_occlusion(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -1.5),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let view = camera.view();
    let half = camera.fov_y * 0.5;
    let focal = cos(half) / sin(half) * screen.y * 0.5;
    let params = ModelParams {
        shading: Shading::Unlit,
        double_sided: true,
        ..ModelParams::DEFAULT
    };
    // [edge, middle] of the panel, for the raw and the baked model.
    let mut seen = [[Color::BLACK; 2]; 2];
    for (k, model) in [AO_PANEL_RAW, AO_PANEL].into_iter().enumerate() {
        // Several identical frames: the 3DS LCD is double-buffered.
        for _ in 0..3 {
            renderer.begin_frame(Color::BLACK);
            renderer.set_camera(&camera);
            renderer.set_light(&DEFAULT_LIGHT);
            renderer.draw_model(model, &Transform3::default(), Material::VertexLit, &params);
            renderer.end_frame();
        }
        for (i, x) in [-0.46f32, 0.0].into_iter().enumerate() {
            let v = view.transform_point(Vec3::new(x, 0.0, 0.0));
            let px = screen.x * 0.5 + v.x * focal / v.z;
            let py = screen.y * 0.5 - v.y * focal / v.z;
            let Some(c) = renderer.read_pixel(px as u32, py as u32) else {
                return Ok(false);
            };
            seen[k][i] = c;
        }
    }
    let luma = |c: Color| (c.r as i32 * 3 + c.g as i32 * 6 + c.b as i32) / 10;
    let [[raw_edge, raw_mid], [ao_edge, ao_mid]] = seen;
    if luma(raw_mid) < 200 || (luma(raw_edge) - luma(raw_mid)).abs() > 24 {
        return Err("ambient occlusion: the panel without AO is not evenly white");
    }
    if (luma(ao_mid) - luma(raw_mid)).abs() > 24 {
        return Err("ambient occlusion: the open middle of the panel darkened");
    }
    if luma(raw_edge) - luma(ao_edge) < 48 {
        return Err("ambient occlusion: no baked occlusion next to the fins");
    }
    if (ao_edge.r as i32 - ao_edge.b as i32).abs() > 24 {
        return Err("ambient occlusion: the occlusion tinted the panel");
    }
    Ok(true)
}

/// The post step's card (`[models.selftest_post]`): orange (200, 60, 20),
/// its colors graded through [`POST_LUT`] by the consoles' bake.
pub const POST_CARD: ModelId = ModelId::from_path("models/selftest_post");
/// `luts/selftest`: a channel rotation, `(r, g, b) → (g, b, r)`.
pub const POST_LUT: trino_core::LutId = trino_core::LutId::of("luts/selftest");
/// `luts/dusk`: the second look the `lut mix` step mixes toward.
pub const POST_LUT_DUSK: trino_core::LutId = trino_core::LutId::of("luts/dusk");
/// The card as it should look graded, on every target.
pub const POST_GRADED: Color = Color::rgb(60, 20, 200);

/// Post-processing (issue #64, ADR 0033), each target at its tier
/// (`Caps::post_tier`):
///
/// 1. **Grading.** The orange card drawn unlit with `set_post(grading:
///    luts/selftest)` is blue (60, 20, 200) on every target: the PC and the
///    Web grade the frame through the LUT, the consoles (and the PC's
///    console profiles) draw what their bake graded into its vertex colors.
///    Orange there means the grading never happened.
/// 2. **Bloom or glow.** Beside a small card, the frame is brighter with
///    `set_post(bloom)` plus a [`trino_core::Glow`] halo than without: the
///    Full tier blooms (the halo, `GlowMode::Baked`, draws nothing there),
///    the Baked tier draws the halo.
/// 3. **Speed blur.** With `set_speed_blur` streaking toward the screen's
///    edge behind the small card, the same spot beside it catches the
///    card's color on the Full tier; the Baked tier ignores the call and
///    draws the frame without it.
///
/// `Ok(false)` where `read_pixel` is unsupported (after drawing both).
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn post(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    use trino_core::{Bloom, Glow, PostSettings, PostTier};
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -1.5),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let view = camera.view();
    let half = camera.fov_y * 0.5;
    let focal = cos(half) / sin(half) * screen.y * 0.5;
    let at = |p: Vec3| {
        let v = view.transform_point(p);
        (
            (screen.x * 0.5 + v.x * focal / v.z) as u32,
            (screen.y * 0.5 - v.y * focal / v.z) as u32,
        )
    };
    let unlit = ModelParams {
        shading: Shading::Unlit,
        double_sided: true,
        ..ModelParams::DEFAULT
    };
    let grade = PostSettings {
        grading: Some(POST_LUT),
        ..PostSettings::DEFAULT
    };
    // 1. The graded card, filling the middle.
    for _ in 0..3 {
        renderer.begin_frame(Color::BLACK);
        renderer.set_camera(&camera);
        renderer.set_light(&DEFAULT_LIGHT);
        renderer.set_post(Some(&grade));
        renderer.draw_model(
            POST_CARD,
            &Transform3::default(),
            Material::VertexLit,
            &unlit,
        );
        renderer.end_frame();
    }
    let (cx, cy) = at(Vec3::ZERO);
    let graded = renderer.read_pixel(cx, cy);
    // 2. A small card, with and without bloom + its halo.
    let small = Transform3 {
        scale: Vec3::new(0.3, 0.3, 0.3),
        ..Transform3::default()
    };
    let bloom = PostSettings {
        bloom: Some(Bloom {
            threshold: 0.2,
            intensity: 2.0,
            radius: 0.8,
        }),
        ..grade
    };
    let glow = Glow::new(0.6, Color::WHITE);
    let beside = at(Vec3::new(0.2, 0.0, 0.0));
    let mut seen = [None; 2];
    for (k, on) in [false, true].into_iter().enumerate() {
        for _ in 0..3 {
            renderer.begin_frame(Color::BLACK);
            renderer.set_camera(&camera);
            renderer.set_light(&DEFAULT_LIGHT);
            renderer.set_post(Some(if on { &bloom } else { &grade }));
            renderer.draw_model(POST_CARD, &small, Material::VertexLit, &unlit);
            if on {
                trino_core::draw_glow(renderer, &glow, Vec3::new(0.0, 0.0, -0.01));
            }
            renderer.end_frame();
        }
        seen[k] = renderer.read_pixel(beside.0, beside.1);
    }
    // 3. The small card again, its streaks running from `beside` across
    // it, toward the screen's edge on the card's side.
    let card = at(Vec3::ZERO);
    let streak = trino_core::SpeedBlur {
        center: Vec2::new(if beside.0 > card.0 { 0.0 } else { 1.0 }, 0.5),
        strength: 0.6,
        inner_radius: 0.0,
        feather: 0.05,
    };
    let mut blurred = [None; 2];
    for (k, on) in [false, true].into_iter().enumerate() {
        for _ in 0..3 {
            renderer.begin_frame(Color::BLACK);
            renderer.set_camera(&camera);
            renderer.set_light(&DEFAULT_LIGHT);
            renderer.set_post(Some(&grade));
            renderer.set_speed_blur(on.then_some(&streak));
            renderer.draw_model(POST_CARD, &small, Material::VertexLit, &unlit);
            renderer.end_frame();
        }
        blurred[k] = renderer.read_pixel(beside.0, beside.1);
    }
    renderer.begin_frame(Color::BLACK);
    renderer.end_frame();
    let (Some(c), [Some(dark), Some(lit)], [Some(sharp), Some(streaked)]) = (graded, seen, blurred)
    else {
        return Ok(false);
    };
    let near = |a: Color, b: Color, tol: u8| {
        a.r.abs_diff(b.r) <= tol && a.g.abs_diff(b.g) <= tol && a.b.abs_diff(b.b) <= tol
    };
    if near(c, Color::rgb(200, 60, 20), 40) {
        return Err(if caps.post_tier == PostTier::Full {
            "post: the card is not graded (the post stack ran no LUT)"
        } else {
            "post: the card is not graded (the console bake ignored `grading`)"
        });
    }
    if !near(c, POST_GRADED, 28) {
        return Err("post: the graded card has the wrong color");
    }
    // The card is blue once graded: weigh the channels alike.
    let level = |c: Color| (c.r as i32 + c.g as i32 + c.b as i32) / 3;
    if caps.post_tier == PostTier::Full {
        if level(streaked) < level(sharp) + 12 {
            return Err("post: no speed blur beside the card");
        }
    } else if !near(streaked, sharp, 2) {
        return Err("post: a console drew the speed blur");
    }
    if level(lit) < level(dark) + 12 {
        return Err(if caps.post_tier == PostTier::Full {
            "post: no bloom beside the card"
        } else {
            "post: no glow beside the card"
        });
    }
    Ok(true)
}

/// The shadows step's floor, post and ball (`[models.selftest_shadow_*]`).
pub const SHADOW_FLOOR: ModelId = ModelId::from_path("models/selftest_shadow_floor");
pub const SHADOW_POST: ModelId = ModelId::from_path("models/selftest_shadow_post");
pub const SHADOW_BALL: ModelId = ModelId::from_path("models/selftest_shadow_ball");
/// Where the post stands and the ball floats.
pub const SHADOW_POST_AT: Vec3 = Vec3::new(-1.2, 0.0, 0.6);
pub const SHADOW_BALL_AT: Vec3 = Vec3::new(0.6, 0.9, -0.6);

/// The shadows step's sun.
pub const SHADOW_SUN: Light = Light {
    dir: Vec3::new(0.45, -0.8, 0.35),
    ..DEFAULT_LIGHT
};

/// The shadows step's camera.
pub fn shadow_camera() -> Camera3 {
    Camera3 {
        eye: Vec3::new(0.0, 4.2, -6.5),
        target: Vec3::new(0.0, 0.2, 0.4),
        fov_y: 50.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    }
}

/// One frame of the shadows scene: the floor (the receiver), the post
/// (`ShadowCast::Mesh`) and the ball (`ShadowCast::Auto`), with
/// `shadows` (or none).
pub fn shadow_scene(renderer: &mut dyn Renderer, shadows: Option<&ShadowSettings>) {
    renderer.begin_frame(Color::rgb(140, 175, 220));
    renderer.set_camera(&shadow_camera());
    renderer.set_light(&SHADOW_SUN);
    renderer.set_shadows(shadows);
    renderer.set_shadow_receivers(&[ShadowPlane::horizontal(Vec3::ZERO, 4.0, 4.0)]);
    let at = |p: Vec3| Transform3 {
        position: p,
        ..Default::default()
    };
    let cast = |shadow| ModelParams {
        shadow,
        ..ModelParams::DEFAULT
    };
    renderer.draw_model(
        SHADOW_FLOOR,
        &at(Vec3::ZERO),
        Material::VertexLit,
        &ModelParams::DEFAULT,
    );
    renderer.draw_model(
        SHADOW_POST,
        &at(SHADOW_POST_AT),
        Material::VertexLit,
        &cast(ShadowCast::Mesh),
    );
    renderer.draw_model(
        SHADOW_BALL,
        &at(SHADOW_BALL_AT),
        Material::VertexLit,
        &cast(ShadowCast::auto(0.35)),
    );
    renderer.end_frame();
}

/// Shadows ([`trino_core::shadow`], ADR 0025), at each target's tier: the
/// post's shadow along the light (projected on the N64 and the 3DS, the
/// map on the PC) and the ball's (a blob straight down on the N64, along
/// the light elsewhere) darken the floor where they land; the open floor
/// stays as it was. `Ok(false)` where `read_pixel` is unsupported.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn shadows(
    renderer: &mut dyn Renderer,
    platform: &mut dyn Platform,
) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let camera = shadow_camera();
    let view = camera.view();
    let half = camera.fov_y * 0.5;
    let focal = cos(half) / sin(half) * screen.y * 0.5;
    // Where the light's ray through `p` meets the floor.
    let l = SHADOW_SUN.dir;
    let ground = |p: Vec3| Vec3::new(p.x - l.x * p.y / l.y, 0.0, p.z - l.z * p.y / l.y);
    let post = ground(SHADOW_POST_AT + Vec3::new(0.0, 1.0, 0.0));
    let ball = if caps.shadow_tier == ShadowTier::Blob {
        Vec3::new(SHADOW_BALL_AT.x, 0.0, SHADOW_BALL_AT.z - 0.1)
    } else {
        ground(SHADOW_BALL_AT)
    };
    let open = Vec3::new(-2.6, 0.0, -2.0);
    let points = [post, ball, open];
    let mut seen = [[Color::BLACK; 3]; 2];
    let mut stats = trino_core::ShadowStats::default();
    for (k, on) in [false, true].into_iter().enumerate() {
        let settings = on.then_some(ShadowSettings::DEFAULT);
        // Several identical frames: the 3DS LCD is double-buffered.
        for _ in 0..3 {
            shadow_scene(renderer, settings.as_ref());
        }
        if on {
            stats = renderer.stats().shadows;
        }
        for (i, p) in points.into_iter().enumerate() {
            let v = view.transform_point(p);
            let px = screen.x * 0.5 + v.x * focal / v.z;
            let py = screen.y * 0.5 - v.y * focal / v.z;
            let Some(c) = renderer.read_pixel(px as u32, py as u32) else {
                return Ok(false);
            };
            seen[k][i] = c;
        }
    }
    let luma = |c: Color| (c.r as i32 * 3 + c.g as i32 * 6 + c.b as i32) / 10;
    let [off, on] = seen;
    let mut line = TextBuf::<160>::new();
    let _ = core::fmt::write(
        &mut line,
        format_args!(
            "TRINO_SHADOWS: tier={} blobs={} planar={} mapped={} tris={} post={}->{} ball={}->{} \
             open={}->{}\n",
            caps.shadow_tier.key(),
            stats.blobs,
            stats.planar,
            stats.mapped,
            stats.tris,
            luma(off[0]),
            luma(on[0]),
            luma(off[1]),
            luma(on[1]),
            luma(off[2]),
            luma(on[2]),
        ),
    );
    platform.log(line.as_str());
    if luma(off[0]) - luma(on[0]) < 30 {
        return Err("shadows: no shadow of the post on the floor");
    }
    if luma(off[1]) - luma(on[1]) < 30 {
        return Err("shadows: no shadow of the ball on the floor");
    }
    if (luma(off[2]) - luma(on[2])).abs() > 6 {
        return Err("shadows: the open floor changed");
    }
    if stats.blobs + stats.planar + stats.mapped < 2 {
        return Err("shadows: the frame counted no shadows");
    }
    Ok(true)
}

/// The far-blob golden's distances (`shadow_far_scene`), meters.
pub const SHADOW_FAR_AT: [f32; 6] = [4.0, 9.0, 18.0, 35.0, 60.0, 100.0];

/// The far-blob golden (the N64's `shadows_far`, ADR 0025): blobs on a
/// 256 m floor (the shadows floor 32 times over) out to 100 m from a low
/// camera, where the RDP's compressed z steps are coarsest: each lies on
/// the floor without fighting it. The casters are small balls on the
/// floor, each blob wider the farther it is (a pixel tall or more).
pub fn shadow_far_scene(renderer: &mut dyn Renderer) {
    renderer.begin_frame(Color::rgb(140, 175, 220));
    renderer.set_camera(&shadow_far_camera());
    renderer.set_light(&SHADOW_SUN);
    renderer.set_shadows(Some(&ShadowSettings {
        distance: 200.0,
        ..ShadowSettings::DEFAULT
    }));
    renderer.set_shadow_receivers(&[ShadowPlane::ground(0.0)]);
    renderer.draw_model(
        SHADOW_FLOOR,
        &Transform3 {
            scale: Vec3::new(32.0, 1.0, 32.0),
            ..Default::default()
        },
        Material::VertexLit,
        &ModelParams::DEFAULT,
    );
    for (k, z) in SHADOW_FAR_AT.iter().enumerate() {
        renderer.draw_model(
            SHADOW_BALL,
            &Transform3 {
                position: shadow_far_ball(k),
                scale: Vec3::new(0.1, 0.1, 0.1),
                ..Default::default()
            },
            Material::VertexLit,
            &ModelParams {
                shadow: ShadowCast::Blob {
                    radius: 0.5 + z * 0.06,
                },
                ..ModelParams::DEFAULT
            },
        );
    }
    renderer.end_frame();
}

/// [`shadow_far_scene`]'s camera: eye height 3 m, looking down the floor.
pub fn shadow_far_camera() -> Camera3 {
    Camera3 {
        eye: Vec3::new(0.0, 3.0, -4.0),
        target: Vec3::new(0.0, 0.6, 40.0),
        fov_y: 50.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    }
}

/// Where [`shadow_far_scene`]'s `k`th ball sits (alternating sides).
pub fn shadow_far_ball(k: usize) -> Vec3 {
    let z = SHADOW_FAR_AT[k];
    let side = if k.is_multiple_of(2) { -0.3 } else { 0.3 };
    Vec3::new(side * z * 0.2, 0.08, z)
}

/// Blob casters in [`shadow_crowd_scene`]: a football match's players.
pub const SHADOW_CROWD: usize = 22;

/// The blob cost scene (the N64's `shadow cost`): [`SHADOW_CROWD`] small
/// balls in a 6 x 4 grid over the shadows floor, each casting a blob
/// (`shadows` on) or not.
pub fn shadow_crowd_scene(renderer: &mut dyn Renderer, shadows: bool) {
    renderer.begin_frame(Color::rgb(140, 175, 220));
    renderer.set_camera(&shadow_camera());
    renderer.set_light(&SHADOW_SUN);
    renderer.set_shadows(shadows.then_some(&ShadowSettings::DEFAULT));
    renderer.set_shadow_receivers(&[ShadowPlane::horizontal(Vec3::ZERO, 4.0, 4.0)]);
    renderer.draw_model(
        SHADOW_FLOOR,
        &Transform3::default(),
        Material::VertexLit,
        &ModelParams::DEFAULT,
    );
    let cast = ModelParams {
        shadow: ShadowCast::Blob { radius: 0.3 },
        ..ModelParams::DEFAULT
    };
    for i in 0..SHADOW_CROWD {
        let (x, z) = ((i % 6) as f32 - 2.5, (i / 6) as f32 - 1.5);
        renderer.draw_model(
            SHADOW_BALL,
            &Transform3 {
                position: Vec3::new(x * 1.1, 0.3, z * 1.2),
                scale: Vec3::new(0.5, 0.5, 0.5),
                ..Default::default()
            },
            Material::VertexLit,
            &cast,
        );
    }
    renderer.end_frame();
}

/// One frame of the water test scene: the sheet (`params`) over a red
/// floor from `camera`, at `time` with `ripples` (the `water` step, and the
/// 3DS's GPU-vs-CPU water frame).
pub fn water_scene(
    r: &mut dyn Renderer,
    camera: &Camera3,
    params: &ModelParams,
    time: f32,
    ripples: &[trino_core::Ripple],
) {
    let floor = ModelParams {
        shading: Shading::Unlit,
        tint: Color::rgba(255, 0, 0, 255),
        emissive: Color::rgba(255, 0, 0, 255),
        ..ModelParams::DEFAULT
    };
    r.begin_frame(Color::BLACK);
    r.set_camera(camera);
    r.set_light(&DEFAULT_LIGHT);
    r.set_water(time, ripples);
    r.draw_model(
        BLOCK,
        &Transform3 {
            position: Vec3::new(0.0, -1.0, 0.0),
            rotation: Vec3::ZERO,
            scale: Vec3::new(6.0, 1.0, 6.0),
        },
        Material::VertexLit,
        &floor,
    );
    r.draw_model(
        WATER_SHEET,
        &Transform3::default(),
        Material::VertexLit,
        params,
    );
    r.end_frame();
}

/// The water scene as the 3DS's GPU water path takes it (the whole sheet
/// past the near plane): a swell, a ripple, the two layers flowing, a
/// glint. `(camera, params, time, ripples)`.
pub fn gpu_water_scene() -> (Camera3, ModelParams, f32, [trino_core::Ripple; 1]) {
    let camera = Camera3 {
        eye: Vec3::new(0.0, 5.0, -5.5),
        target: Vec3::new(0.0, 0.0, 0.3),
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let params = ModelParams {
        texture: Some(WATER_TEX),
        detail: Some(DetailTexture::new(WATER_DETAIL, 1)),
        gloss: 200,
        water: Some(trino_core::Water {
            flow_speed: Vec2::new(0.2, 0.7),
            detail_flow: Vec2::new(0.5, -0.6),
            wave_amplitude: 0.15,
            wave_frequency: 0.7,
            ripple_responsiveness: 1.0,
        }),
        ..ModelParams::DEFAULT
    };
    let ripple = trino_core::Ripple {
        pos: Vec2::new(0.4, -0.3),
        age: 0.5,
        strength: 0.12,
    };
    (camera, params, 1.3, [ripple])
}

/// The water self-test's sheet: 4 × 4 m, 8 × 8 quads at y 0, translucent
/// blue (`[models.selftest_water]`).
pub const WATER_SHEET: ModelId = ModelId::from_path("models/selftest_water");
pub const WATER_TEX: SpriteId = SpriteId::from_path("sprites/tex_water");
pub const WATER_DETAIL: SpriteId = SpriteId::from_path("sprites/tex_ripples");

/// Water surfaces ([`trino_core::water`], ADR 0015): the sheet over a red
/// floor, seen from above at an angle, on every tier.
/// - **Translucent**: the floor shows through (red and blue both).
/// - **Swell**: a tall swell moves the surface (and its light).
/// - **Ripples**: a ripple's ring shows around its center (the consoles
///   draw it as a ring on the surface, the PC per pixel).
/// - **Flow**: later in time the layers have moved.
///
/// Each is two frames that must differ at probes over the sheet (or, for
/// the blend, one in between the two colors). `Ok(false)` where
/// `read_pixel` is unsupported.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn water(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    use trino_core::{Ripple, Water};
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 3.0, -2.2),
        target: Vec3::new(0.0, 0.0, 0.2),
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let calm = Water {
        flow_speed: Vec2::new(0.2, 0.7),
        detail_flow: Vec2::new(0.5, -0.6),
        wave_amplitude: 0.0,
        wave_frequency: 0.5,
        ripple_responsiveness: 1.0,
    };
    let base = ModelParams {
        shading: Shading::Unlit,
        texture: Some(WATER_TEX),
        detail: Some(DetailTexture::new(WATER_DETAIL, 1)),
        water: Some(calm),
        ..ModelParams::DEFAULT
    };
    let view = camera.view();
    let half = camera.fov_y * 0.5;
    let focal = cos(half) / sin(half) * screen.y * 0.5;
    let pixel = |world: Vec3| {
        let v = view.transform_point(world);
        (
            (screen.x * 0.5 + v.x * focal / v.z) as u32,
            (screen.y * 0.5 - v.y * focal / v.z) as u32,
        )
    };
    // Probes: a ring of 8 at 0.64 m around the middle (where the ripple
    // below spreads to), and its center.
    let mut probes = [(0u32, 0u32); 9];
    for (k, p) in probes.iter_mut().enumerate().take(8) {
        let a = k as f32 * core::f32::consts::PI / 4.0;
        *p = pixel(Vec3::new(0.64 * cos(a), 0.0, 0.64 * sin(a)));
    }
    probes[8] = pixel(Vec3::ZERO);
    let ripple = Ripple {
        pos: Vec2::new(0.0, 0.0),
        age: 0.4,
        strength: 0.12,
    };
    // One frame of the sheet over the floor; the probes' colors.
    let frame = |r: &mut dyn Renderer,
                 params: &ModelParams,
                 time: f32,
                 ripples: &[Ripple]|
     -> Option<[Color; 9]> {
        // Several identical frames: the 3DS LCD is double-buffered.
        for _ in 0..3 {
            water_scene(r, &camera, params, time, ripples);
        }
        let mut out = [Color::BLACK; 9];
        for (o, &(x, y)) in out.iter_mut().zip(&probes) {
            *o = r.read_pixel(x, y)?;
        }
        Some(out)
    };
    let Some(still) = frame(renderer, &base, 0.0, &[]) else {
        return Ok(false);
    };
    // Translucent: the red floor through the blue water, in the middle.
    let c = still[8];
    if !(c.r > 40 && c.r < 230 && c.b > 50) {
        return Err("water: the floor does not show through the water");
    }
    let differ = |a: &[Color; 9], b: &[Color; 9]| {
        a.iter()
            .zip(b)
            .filter(|(x, y)| {
                let d = |p: u8, q: u8| (p as i32 - q as i32).abs();
                d(x.r, y.r) + d(x.g, y.g) + d(x.b, y.b) > 24
            })
            .count()
    };
    let lit = ModelParams {
        shading: Shading::Gouraud,
        ..base
    };
    let flat_lit = frame(renderer, &lit, 0.0, &[]).ok_or("water: read-back failed")?;
    let swell = Water {
        wave_amplitude: 0.4,
        wave_frequency: 0.7,
        ..calm
    };
    let swelling = frame(
        renderer,
        &ModelParams {
            water: Some(swell),
            ..lit
        },
        0.0,
        &[],
    )
    .ok_or("water: read-back failed")?;
    if differ(&flat_lit, &swelling) < 3 {
        return Err("water: the swell did not move the surface");
    }
    let rippled = frame(renderer, &base, 0.0, &[ripple]).ok_or("water: read-back failed")?;
    if differ(&still, &rippled) < 3 {
        return Err("water: a ripple left no ring");
    }
    // The flow on high-contrast layers (the quadrants and the white/gray
    // detail): the texture half a repeat on, then the detail layer alone.
    let quads = ModelParams {
        texture: Some(QUADRANTS16),
        detail: Some(DetailTexture::new(DETAIL, 0)),
        water: Some(Water {
            flow_speed: Vec2::new(0.0, 0.5),
            detail_flow: Vec2::new(0.0, 0.0),
            ..calm
        }),
        ..base
    };
    let start = frame(renderer, &quads, 0.0, &[]).ok_or("water: read-back failed")?;
    let later = frame(renderer, &quads, 1.0, &[]).ok_or("water: read-back failed")?;
    if differ(&start, &later) < 3 {
        return Err("water: the texture did not flow");
    }
    let detail_flows = ModelParams {
        water: Some(Water {
            flow_speed: Vec2::new(0.0, 0.0),
            detail_flow: Vec2::new(0.5, 0.0),
            ..calm
        }),
        ..quads
    };
    let start = frame(renderer, &detail_flows, 0.0, &[]).ok_or("water: read-back failed")?;
    let later = frame(renderer, &detail_flows, 1.0, &[]).ok_or("water: read-back failed")?;
    if differ(&start, &later) < 3 {
        return Err("water: the detail layer did not flow");
    }
    Ok(true)
}

/// Local lights ([`trino_core::light`]): the white slot card lit only by
/// a dim ambient, then with a red point light in front of its left column.
/// The left column turns red, the right one (out of reach) stays gray, on
/// every tier (per pixel on PC, per vertex on the consoles); the lit frame
/// draws nothing on the N64's RSP (`RspReject::LocalLight`), and the next
/// frame without lights is the unlit one again (cleared at
/// `begin_frame`). `Ok(false)` where `read_pixel` is unsupported.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn local_lights(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -1.5),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    // Ambient only: the global light travels away from the viewer.
    let dim = Light {
        dir: Vec3::new(0.0, 0.0, -1.0),
        ambient: 0.35,
        ..DEFAULT_LIGHT
    };
    let lamp = LocalLight::point(Vec3::new(-0.4, 0.0, -0.25), Color::rgb(255, 0, 0), 0.6)
        .with_intensity(3.0);
    let view = camera.view();
    let half = camera.fov_y * 0.5;
    let focal = cos(half) / sin(half) * screen.y * 0.5;
    let probe = |r: &mut dyn Renderer, x: f32| {
        let v = view.transform_point(Vec3::new(x, 0.0, 0.0));
        let px = screen.x * 0.5 + v.x * focal / v.z;
        let py = screen.y * 0.5 - v.y * focal / v.z;
        r.read_pixel(px as u32, py as u32)
    };
    let mut rsp_lit = 0;
    let mut seen = [[Color::BLACK; 2]; 3];
    for (pass, lights) in [&[][..], &[lamp][..], &[][..]].into_iter().enumerate() {
        // Several identical frames: the 3DS LCD is double-buffered.
        for _ in 0..3 {
            renderer.begin_frame(Color::BLACK);
            renderer.set_camera(&camera);
            renderer.set_light(&dim);
            renderer.set_local_lights(lights);
            renderer.draw_model(
                SLOTS_CARD,
                &Transform3::default(),
                Material::VertexLit,
                &ModelParams::DEFAULT,
            );
            renderer.end_frame();
        }
        if pass == 1 {
            rsp_lit = renderer.stats().tnl.rsp_draws;
        }
        for (k, x) in [-0.4f32, 0.4].into_iter().enumerate() {
            let Some(c) = probe(renderer, x) else {
                return Ok(false);
            };
            seen[pass][k] = c;
        }
    }
    let gray = |c: Color| c.r.abs_diff(c.g) <= 24 && c.g.abs_diff(c.b) <= 24 && c.g > 40;
    let [off, on, after] = seen;
    if !(gray(off[0]) && gray(off[1])) {
        return Err("local lights: the unlit card is not gray");
    }
    if !(on[0].r as i32 >= on[0].g as i32 + 40 && on[0].r as i32 >= off[0].r as i32 + 30) {
        return Err("local lights: the lit column did not turn red");
    }
    if !gray(on[1]) {
        return Err("local lights: a light reached past its radius");
    }
    if rsp_lit != 0 {
        return Err("local lights: a lit draw stayed on the N64 RSP");
    }
    if after != off {
        return Err("local lights: lights survived begin_frame");
    }
    Ok(true)
}

/// The `scene lights` step's lamps, on entities 0 to 5: a red point light by
/// the card's left column, a green spot at its right one, and four faint ones
/// no target has to spare a place for when it takes only two.
#[cfg(any(not(target_os = "none"), feature = "scene-lights"))]
static SCENE_LAMPS: [trino_core::SceneLight; 3] = {
    const fn lamp(light: LocalLight) -> trino_core::SceneLight {
        trino_core::SceneLight {
            node: 0,
            light,
            shadow: trino_core::LampShadow::NONE,
        }
    }
    let along = Vec3::new(0.0, 0.0, 1.0);
    let red = LocalLight::point(Vec3::ZERO, Color::rgb(255, 0, 0), 0.6).with_intensity(3.0);
    let green = LocalLight::spot(Vec3::ZERO, along, 0.52, 0.66, Color::rgb(0, 255, 0), 2.0);
    let faint = LocalLight::point(Vec3::ZERO, Color::rgb(0, 0, 40), 0.3);
    [lamp(red), lamp(green), lamp(faint)]
};

/// Lights of a scene ([`trino_core::scene_light`], ADR 0088): six lamps on
/// entities, of which every target draws the two that matter, a point and a
/// spot's cone, each on its column of the card; and the red one's entity
/// despawned, dark in that very frame. `Ok(false)` where `read_pixel` is
/// unsupported.
#[cfg(any(not(target_os = "none"), feature = "scene-lights"))]
#[inline(never)]
pub fn scene_lights(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    use trino_core::{Entity, EntityStore, LightPicker, LightView, SceneLights};
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -1.5),
        ..Camera3::DEFAULT
    };
    let dim = Light {
        dir: Vec3::new(0.0, 0.0, -1.0),
        ambient: 0.35,
        ..DEFAULT_LIGHT
    };
    let mut world: EntityStore<6> = EntityStore::new();
    let mut red = None;
    // The faint ones first: the order of the scene decides nothing.
    for (light, x, z) in [
        (3, 0.0, -0.2),
        (3, 0.1, -0.2),
        (3, -0.1, -0.2),
        (3, 0.0, -0.3),
        (1, -0.4, -0.25),
        (2, 0.4, -0.8),
    ] {
        let mut e = Entity {
            light,
            ..Entity::EMPTY
        };
        e.matrix.m[0][3] = x;
        e.matrix.m[2][3] = z;
        let id = world.spawn(e);
        if light == 1 {
            red = id;
        }
    }
    let mut picker = LightPicker::new();
    let view = LightView::new(&camera, screen);
    let mut seen = [[Color::BLACK; 2]; 2];
    for (pass, seen) in seen.iter_mut().enumerate() {
        if pass == 1 {
            red.map(|id| world.despawn(id));
        }
        // Several frames: the 3DS LCD is double-buffered.
        for _ in 0..3 {
            let lamps = world.light_sources(SceneLights::List(&SCENE_LAMPS), u64::MAX);
            picker.pick(&view, &caps, 1.0 / 60.0, lamps);
            if picker.lights().len() != (caps.max_local_lights as usize).min(world.len()) {
                return Err("scene lights: not as many as the target takes");
            }
            renderer.begin_frame(Color::BLACK);
            renderer.set_camera(&camera);
            renderer.set_light(&dim);
            picker.apply(renderer);
            renderer.draw_model(
                SLOTS_CARD,
                &Transform3::default(),
                Material::VertexLit,
                &ModelParams::DEFAULT,
            );
            renderer.end_frame();
        }
        for (got, x) in seen.iter_mut().zip([-0.4, 0.4]) {
            let at = camera.world_to_screen(Vec3::new(x, 0.0, 0.0), screen);
            let Some(c) = at.and_then(|p| renderer.read_pixel(p.x as u32, p.y as u32)) else {
                return Ok(false);
            };
            *got = c;
        }
    }
    let over = |a: u8, b: u8| a as i32 >= b as i32 + 40;
    let [[left, right], [dark, still]] = seen;
    if !over(left.r, left.g) {
        return Err("scene lights: the left column is not red");
    }
    if !over(right.g, right.r) || !over(still.g, still.r) {
        return Err("scene lights: the spot's cone is not on the right column");
    }
    if over(dark.r, dark.g) {
        return Err("scene lights: a despawned lamp still lights");
    }
    Ok(true)
}

/// The boar pre-rendered from 8 yaws (`cargo xtask impostor bake
/// selftest-boar`): its `TIMP` table; the atlas is
/// `sprites/impostor-selftest-boar` (CI4 within TMEM on the N64).
pub const BOAR_IMPOSTOR: BlobId = BlobId::from_path("blobs/impostor-selftest-boar");

/// Impostors: the baked table parses on the target, the view seen from the
/// side is the side view on every target (the core's deterministic yaw),
/// the draw is one billboard of exactly 2 triangles, and the boar's body
/// shows at its center. `Ok(false)` where `read_pixel` is unsupported.
pub fn impostor(
    renderer: &mut dyn Renderer,
    platform: &mut dyn Platform,
) -> Result<bool, &'static str> {
    let bytes = platform
        .blob(BOAR_IMPOSTOR)
        .ok_or("impostor: table blob missing")?;
    let imp = Impostor::parse(bytes).map_err(|_| "impostor: table does not parse")?;
    if imp.views != 8 {
        return Err("impostor: expected 8 views");
    }
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    // From the boar's right (+X), 6 m away, level with its center.
    let center = imp.center;
    let eye = Vec3::new(center.x + 6.0, center.y, center.z);
    if imp.view_for(&trino_core::Mat34::IDENTITY, eye) != 2 {
        return Err("impostor: the side camera picked the wrong view");
    }
    let camera = Camera3 {
        eye,
        target: center,
        fov_y: 0.6,
        ..Camera3::DEFAULT
    };
    for _ in 0..3 {
        renderer.begin_frame(Color::BLACK);
        renderer.set_camera(&camera);
        renderer.set_light(&DEFAULT_LIGHT);
        imp.draw(renderer, &trino_core::Mat34::IDENTITY, eye, Color::WHITE);
        renderer.end_frame();
    }
    let stats = renderer.stats();
    if stats.tris != 2 || stats.sprites != 1 {
        return Err("impostor: not one billboard of 2 triangles");
    }
    let Some(got) = renderer.read_pixel(screen.x as u32 / 2, screen.y as u32 / 2) else {
        return Ok(false);
    };
    // The boar is brown: lit, and redder than it is blue.
    if (got.r as u32 + got.g as u32 + got.b as u32) < 60 || got.r <= got.b {
        return Err("impostor: the center pixel is not the boar");
    }
    Ok(true)
}

/// Sparks baked per platform (`[particles.selftest-sparks]`): the cap is
/// 24 on PC, 8 on the N64 and 16 on the 3DS.
pub const SPARKS: BlobId = BlobId::from_path("particles/selftest-sparks");

/// FNV-1a over the particles' exact positions.
fn particle_hash<const N: usize>(s: &ParticleSystem<N>) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for p in s.particles() {
        for v in [p.pos.x, p.pos.y, p.pos.z] {
            for b in v.to_bits().to_le_bytes() {
                h ^= b as u32;
                h = h.wrapping_mul(0x0100_0193);
            }
        }
    }
    h
}

/// Particle effects: the baked effect parses on the target with this
/// platform's cap, a burst never passes it, the same seed gives the same
/// particles (and another seed others), and drawing them is one billboard
/// per particle. Logs the cap (`TRINO_STEP:particles cap N`).
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn particles(
    renderer: &mut dyn Renderer,
    platform: &mut dyn Platform,
) -> Result<(), &'static str> {
    let bytes = platform
        .blob(SPARKS)
        .ok_or("particles: effect blob missing")?;
    let fx = Effect::parse(bytes).map_err(|_| "particles: effect does not parse")?;
    if fx.max == 0 || fx.max > 24 {
        return Err("particles: the platform cap is not baked in");
    }
    let run = |seed: u32| {
        let mut s: ParticleSystem<32> = ParticleSystem::from_effect(&fx, seed);
        s.burst(100);
        let first = s.len();
        let mut most = first;
        for _ in 0..45 {
            s.update(1.0 / 30.0);
            most = most.max(s.len());
        }
        (s, first, most)
    };
    let (a, first, most) = run(7);
    let cap = fx.max as usize;
    if first != cap || most > cap {
        return Err("particles: the cap does not hold");
    }
    let (b, ..) = run(7);
    let (c, ..) = run(8);
    if particle_hash(&a) != particle_hash(&b) {
        return Err("particles: the same seed gave different particles");
    }
    if particle_hash(&a) == particle_hash(&c) {
        return Err("particles: another seed gave the same particles");
    }
    renderer.begin_frame(Color::BLACK);
    renderer.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 1.0, -6.0),
        target: Vec3::new(0.0, 1.0, 0.0),
        fov_y: 1.0,
        ..Camera3::DEFAULT
    });
    renderer.set_light(&DEFAULT_LIGHT);
    a.draw(renderer);
    renderer.end_frame();
    if renderer.stats().sprites as usize != a.len() {
        return Err("particles: not one billboard per particle");
    }
    let mut line: TextBuf<48> = TextBuf::new();
    let _ =
        core::fmt::Write::write_fmt(&mut line, format_args!("TRINO_STEP:particles cap {cap}\n"));
    platform.log(line.as_str());
    Ok(())
}

/// The strider's animation graph (`assets/anim/strider.anim.ron`, issue #65).
pub const STRIDER_GRAPH: BlobId = BlobId::from_path("anim/strider");
/// Its model (`[models.strider]`).
pub const STRIDER: ModelId = ModelId::from_path("models/strider");

/// The pose hash every target must reach on [`anim_graph`]'s script: the
/// graph's f32 math is the same additions and products everywhere, and the
/// hash quantizes to 1/4096 (computed on the PC; `xtask/tests/engine_checks.rs`
/// prints it when it moves).
pub const ANIM_GRAPH_HASH: u32 = 0x5dd6_83cb;

/// What the `anim graph` step saw.
#[derive(Debug)]
pub struct AnimGraphReport {
    pub hash: u32,
    pub transitions: u32,
    pub events: u32,
    /// Root motion forward over the script (mm).
    pub root_mm: i32,
    /// Whether the posed strider's pixels were read back.
    pub probed: bool,
}

/// The graph's script: 300 updates at 60 Hz — idle, a walk, a run, a hop
/// on the trigger (refused once while airborne), back to idle. Returns the
/// hash of every update's pose (clips, times, weights), events and root
/// motion, and the instance at the update with the most clips in its pose.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn anim_graph_run(
    g: &trino_core::AnimGraph,
) -> Result<(u32, trino_core::AnimGraphInstance, AnimGraphReport), &'static str> {
    use trino_core::anim::EventId;
    let speed = g
        .param_named("speed")
        .ok_or("anim graph: no `speed` parameter")?;
    let hop = g.param_named("hop").ok_or("anim graph: no `hop` trigger")?;
    let grounded = g
        .param_named("grounded")
        .ok_or("anim graph: no `grounded`")?;
    let mut i = trino_core::AnimGraphInstance::new(g);
    let mut h: u32 = 0x811c_9dc5;
    let mut mix = |v: u32| {
        for b in v.to_le_bytes() {
            h ^= b as u32;
            h = h.wrapping_mul(0x0100_0193);
        }
    };
    let q = |v: f32| trino_core::math3d::to_i32(v * 4096.0) as u32;
    let mut busiest = (0u8, i);
    let (mut events, mut takeoffs, mut z) = (0u32, 0u32, 0.0f32);
    for u in 0..300u32 {
        let v = match u {
            0..=39 => 0.0,
            40..=99 => 0.8,
            100..=139 => 2.0,
            _ => (300 - u) as f32 * 0.005,
        };
        i.set_float(speed, v);
        // The first hop is refused: the strider is not grounded.
        i.set_bool(grounded, u != 120);
        if u == 120 || u == 150 {
            i.set_trigger(hop);
        }
        i.update(g, 1.0 / 60.0);
        let a = i.anim(g);
        mix(a.clip.0);
        mix(q(a.time));
        let mut clips = 1u8;
        if let Some(b) = a.blend {
            mix(b.clip.0);
            mix(q(b.time));
            mix(q(b.weight));
            clips += 1;
        }
        if a.over.weight > 0.0 {
            mix(a.over.clip.0);
            mix(q(a.over.time));
            mix(q(a.over.weight));
            clips += 1;
        }
        if clips > busiest.0 {
            busiest = (clips, i);
        }
        for e in i.events().iter() {
            mix(e.id.0);
            events += 1;
            takeoffs += (e.id == EventId::from_name("sfx:jump")) as u32;
        }
        let d = i.root_motion();
        mix(q(d.translation.x));
        mix(q(d.translation.z));
        z += d.translation.z;
    }
    mix(i.digest());
    if busiest.0 < 3 {
        return Err("anim graph: no pose mixed three clips (blend space into the hop)");
    }
    if takeoffs != 1 {
        return Err("anim graph: the hop's sfx:jump event did not fire exactly once");
    }
    if i.transitions != 2 {
        return Err("anim graph: expected locomotion -> hop -> locomotion");
    }
    if z < 1.0 {
        return Err("anim graph: the walk and run carried the strider less than 1 m");
    }
    let report = AnimGraphReport {
        hash: h,
        transitions: i.transitions,
        events,
        root_mm: trino_core::math3d::to_i32(z * 1000.0),
        probed: false,
    };
    Ok((h, busiest.1, report))
}

/// Animation graphs end to end (issue #65): the baked `anim/strider` graph
/// parses on the target, the script plays the same states, events and root
/// motion on every target (the hash equals [`ANIM_GRAPH_HASH`], the PC's),
/// and the busiest pose — three clips, the blend space fading into the hop
/// (`AnimRef::over`) — draws: the strider covers the screen's center.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn anim_graph(
    renderer: &mut dyn Renderer,
    platform: &mut dyn Platform,
) -> Result<AnimGraphReport, &'static str> {
    // A graph rides its model's group on the consoles (issue #112).
    let bytes = platform
        .group_blob(STRIDER_GRAPH)
        .ok_or("anim graph: anim/strider blob missing")?;
    let g = trino_core::AnimGraph::parse(bytes)
        .map_err(|_| "anim graph: anim/strider does not parse")?;
    if g.model() != STRIDER.0 {
        return Err("anim graph: anim/strider names another model");
    }
    let (hash, busiest, mut report) = anim_graph_run(&g)?;
    let (again, ..) = anim_graph_run(&g)?;
    if hash != again {
        return Err("anim graph: the same script gave another pose hash");
    }
    if hash != ANIM_GRAPH_HASH {
        return Err("anim graph: pose hash differs from the PC's (ANIM_GRAPH_HASH)");
    }
    let clear = Color::rgb(10, 12, 30);
    // Several identical frames: the 3DS LCD is double-buffered.
    for _ in 0..3 {
        renderer.begin_frame(clear);
        renderer.set_camera(&Camera3 {
            eye: Vec3::new(0.0, 1.0, 3.2),
            target: Vec3::new(0.0, 0.9, 0.0),
            fov_y: 1.0,
            ..Camera3::DEFAULT
        });
        renderer.set_light(&DEFAULT_LIGHT);
        renderer.draw_model(
            STRIDER,
            &Transform3 {
                position: Vec3::ZERO,
                rotation: Vec3::new(0.0, core::f32::consts::PI, 0.0),
                scale: Vec3::ONE,
            },
            Material::VertexLit,
            &ModelParams {
                anim: Some(busiest.anim(&g)),
                ..ModelParams::DEFAULT
            },
        );
        renderer.end_frame();
    }
    // Its triangles on whichever path drew them (CPU, the N64's RSP, the
    // PICA200, the PC GPU: exclusive counters).
    let st = renderer.stats();
    let t = &st.tnl;
    if st.not_loaded > 0 {
        return Err("anim graph: models/strider is not loaded");
    }
    if st.tris + t.rsp_tris + t.gpu_tris + t.pc_gpu_tris == 0 {
        return Err("anim graph: the posed strider drew nothing");
    }
    let caps = *renderer.caps();
    let (w, h) = (caps.screen_width as u32, caps.screen_height as u32);
    if let Some(px) = renderer.read_pixel(w / 2, h / 2) {
        if px == clear {
            return Err("anim graph: nothing at the screen's center (the strider's torso)");
        }
        report.probed = true;
    }
    Ok(report)
}

/// What the `foot ik` step saw.
#[derive(Debug)]
pub struct FootIkReport {
    /// The tier's pose (the caps' `anim_ik`) and the forced one.
    pub auto: trino_core::anim::IkPose,
    pub forced: trino_core::anim::IkPose,
    /// Whether the IK frame's pixels were compared with the plain one's.
    pub probed: bool,
    /// The CPU time of 16 IK draws less 16 plain ones (µs, per draw).
    pub us_per_draw: i32,
}

/// The strider standing on a step: its graph's idle feet (`feet()`), the
/// ground under them (the left foot's 0.2 m higher), and the pose's IK.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn ik_scene() -> (trino_core::Mat34, impl Fn(Vec3) -> Option<f32>) {
    let m = trino_core::Mat34::from_rotation_scale_translation(
        Vec3::new(0.0, core::f32::consts::PI, 0.0),
        Vec3::ONE,
        Vec3::ZERO,
    );
    // Facing the camera, the strider's left (+X) is the screen's... left
    // after the turn: world x < 0. The step is under it.
    (m, |p: Vec3| Some(if p.x < 0.0 { 0.2 } else { 0.0 }))
}

/// Foot IK by tier (issue #65): `FootIk::pose` is the 0.2 m step under the
/// left foot where `Caps::anim_ik` is on (PC, Web, 3DS) and nothing on the
/// N64 unless forced; forced, the frame differs from the plain one (the
/// leg bent onto the step) and the tier's frame equals the plain one on the
/// N64 and the forced one elsewhere. The step also times 16 IK draws
/// against 16 plain ones (`TRINO_IK_COST:`, `perf::N64_COST.us_per_ik_draw`).
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn foot_ik(
    renderer: &mut dyn Renderer,
    platform: &mut dyn Platform,
) -> Result<FootIkReport, &'static str> {
    use trino_core::anim::{FootIk, IkPose};
    let bytes = platform
        .group_blob(STRIDER_GRAPH)
        .ok_or("foot ik: anim/strider blob missing")?;
    let g =
        trino_core::AnimGraph::parse(bytes).map_err(|_| "foot ik: anim/strider does not parse")?;
    let mut inst = trino_core::AnimGraphInstance::new(&g);
    for _ in 0..10 {
        inst.update(&g, 1.0 / 60.0);
    }
    let feet = inst
        .feet(&g)
        .ok_or("foot ik: the strider's graph has no feet (IKCH)")?;
    let caps = *renderer.caps();
    let (m, ground) = ik_scene();
    let auto = FootIk::default().pose(&caps, &m, feet, &ground);
    let forced = FootIk {
        force: true,
        ..FootIk::default()
    }
    .pose(&caps, &m, feet, &ground);
    if forced
        != (IkPose {
            left: 200,
            right: 0,
        })
    {
        return Err("foot ik: the forced pose is not the 0.2 m step under the left foot");
    }
    if caps.anim_ik != (auto == forced) || (!caps.anim_ik && !auto.is_none()) {
        return Err("foot ik: the tier's pose does not follow Caps::anim_ik");
    }
    let base = inst.anim(&g);
    let clear = Color::rgb(12, 16, 28);
    let frame_once = |renderer: &mut dyn Renderer, ik: IkPose| {
        renderer.begin_frame(clear);
        renderer.set_camera(&Camera3 {
            eye: Vec3::new(0.0, 0.6, 2.4),
            target: Vec3::new(0.0, 0.5, 0.0),
            fov_y: 1.0,
            ..Camera3::DEFAULT
        });
        renderer.set_light(&DEFAULT_LIGHT);
        renderer.draw_model_matrix(
            STRIDER,
            &m,
            Material::VertexLit,
            &ModelParams {
                anim: Some(base.with_ik(ik)),
                ..ModelParams::DEFAULT
            },
        );
        renderer.end_frame();
    };
    // Each frame three times: the 3DS LCD is double-buffered.
    let frame = |renderer: &mut dyn Renderer, ik: IkPose| {
        for _ in 0..3 {
            frame_once(renderer, ik);
        }
    };
    // A coarse grid over the lower half of the screen: the legs.
    let (w, h) = (caps.screen_width as u32, caps.screen_height as u32);
    let grid = |renderer: &mut dyn Renderer| -> Option<u32> {
        let mut hsh: u32 = 0x811c_9dc5;
        for y in 0..12 {
            for x in 0..16 {
                let c = renderer.read_pixel(w * (2 * x + 1) / 32, h / 2 + h * (2 * y + 1) / 48)?;
                for b in [c.r, c.g, c.b] {
                    hsh ^= b as u32;
                    hsh = hsh.wrapping_mul(0x0100_0193);
                }
            }
        }
        Some(hsh)
    };
    frame(renderer, IkPose::NONE);
    let plain = grid(renderer);
    frame(renderer, forced);
    let bent = grid(renderer);
    frame(renderer, auto);
    let tier = grid(renderer);
    let probed = match (plain, bent, tier) {
        (Some(p), Some(b), Some(t)) => {
            if p == b {
                return Err("foot ik: the forced IK frame is the plain one (no leg moved)");
            }
            if (t == b) != caps.anim_ik || (t == p) == caps.anim_ik {
                return Err("foot ik: the tier's frame is not the plain one (N64) or the IK one");
            }
            true
        }
        _ => false,
    };
    // The cost: 16 draws with both legs solved against 16 without, one a
    // frame: more striders a frame grow the N64 renderer's batch buffers
    // for good (16 at once kept 24 KB the base console's heap can't spare;
    // one is 11 parts, fewer than the showcase's two robots).
    let time = |renderer: &mut dyn Renderer, ik: IkPose| {
        let mut total = 0i64;
        for k in 0..16 {
            renderer.begin_frame(clear);
            renderer.set_light(&DEFAULT_LIGHT);
            let mm = trino_core::Mat34::from_rotation_scale_translation(
                Vec3::new(0.0, k as f32 * 0.3, 0.0),
                Vec3::ONE,
                Vec3::new(k as f32 * 0.01, 0.0, 0.0),
            );
            let t0 = platform.now_micros();
            renderer.draw_model_matrix(
                STRIDER,
                &mm,
                Material::VertexLit,
                &ModelParams {
                    anim: Some(base.with_ik(ik)),
                    ..ModelParams::DEFAULT
                },
            );
            total += platform.now_micros().saturating_sub(t0) as i64;
            renderer.end_frame();
        }
        total
    };
    let both = IkPose {
        left: 200,
        right: -100,
    };
    let plain_us = time(renderer, IkPose::NONE);
    let ik_us = time(renderer, both);
    Ok(FootIkReport {
        auto,
        forced,
        probed,
        us_per_draw: ((ik_us - plain_us) / 16) as i32,
    })
}

#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn log_foot_ik(platform: &mut dyn Platform, r: &FootIkReport) {
    let mut line: TextBuf<128> = TextBuf::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "TRINO_STEP:foot ik tier={} forced={},{} {}\nTRINO_IK_COST: us_per_draw={}\n",
            if r.auto.is_none() { "off" } else { "on" },
            r.forced.left,
            r.forced.right,
            if r.probed { "probed" } else { "drawn" },
            r.us_per_draw
        ),
    );
    platform.log(line.as_str());
}

/// The strider shooting while it runs (`assets/anim/strider_layers.anim.ron`,
/// issue #112): an upper-body layer with a 2D blend space and an additive
/// breath over the locomotion blend space, the hop inertialized.
pub const STRIDER_LAYERS: BlobId = BlobId::from_path("anim/strider_layers");

/// The `anim layers` script's hashes, the same on every target: the whole
/// pose of every update (`AnimPose::digest`), then the pose folded to the
/// base N64's tier (one layer, three clips) and to two layers of six
/// (`AnimPose::fold`). `xtask/tests/asset_groups.rs` prints moved values.
pub const ANIM_LAYERS_HASH: [u32; 3] = [0xf037_ddb5, 0x8802_b891, 0x46e5_8fc2];

/// The joints the renderer poses the strider with for the script's busiest
/// pose (`Renderer::pose_joints`, quantized to 1/1024 m), per tier: one
/// layer of three clips (the base N64), two of six (the Expansion Pak, the
/// 3DS), everything (the New 3DS, the PC, the Web).
pub const ANIM_LAYERS_JOINTS: [u32; 3] = [0x09bf_f162, 0xc98e_71dd, 0xd107_cb25];

/// What the `anim layers` step saw.
#[derive(Debug)]
pub struct AnimLayersReport {
    /// [`ANIM_LAYERS_HASH`]'s three values as computed here.
    pub hash: [u32; 3],
    /// The renderer's joints for the busiest pose (its tier's fold).
    pub joints: u32,
    /// Which [`ANIM_LAYERS_JOINTS`] entry this tier compares with.
    pub tier: usize,
    /// The pose table slot the renderer gave (0: the pose drew as an
    /// `AnimRef`, the base N64).
    pub slot: u16,
    /// Muzzle events and transitions over the script.
    pub events: u32,
    pub transitions: u32,
    /// Whether the frames were read back (layered vs folded compared).
    pub probed: bool,
    /// Grid probes the hardware T&L frame and the CPU's differ at (`None`:
    /// no switch on this backend).
    pub parity: Option<u32>,
    /// CPU time of a layered draw less a folded one (µs; 0 where the tier
    /// folds every pose).
    pub us_per_draw: i32,
}

/// The script: 300 updates at 60 Hz — idle into a walk and a run, the
/// upper layer fading in, the aim sweeping a circle past the 2D space's
/// hull, two shots, an inertialized hop. Returns the hashes, the busiest
/// pose (most samples, an inertial offset running) and what it counted.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn anim_layers_run(
    g: &trino_core::AnimGraph,
) -> Result<([u32; 3], trino_core::anim::AnimPose, u32, u32), &'static str> {
    use trino_core::anim::{AnimLayers, EventId, SampleRole};
    let p = |n: &str| {
        g.param_named(n)
            .ok_or("anim layers: a parameter is missing")
    };
    let (speed, ax, ay) = (p("speed")?, p("aim_x")?, p("aim_y")?);
    let (aiming, fire, hop) = (p("aiming")?, p("fire")?, p("hop")?);
    let mut i = trino_core::AnimGraphInstance::new(g);
    let mut h = [0x811c_9dc5u32; 3];
    let mix = |h: &mut u32, v: u32| {
        for b in v.to_le_bytes() {
            *h ^= b as u32;
            *h = h.wrapping_mul(0x0100_0193);
        }
    };
    let two = AnimLayers {
        layers: 2,
        clips: 6,
    };
    let mut busiest = (0u8, trino_core::anim::AnimPose::EMPTY);
    let (mut events, mut inertial, mut tri) = (0u32, false, false);
    for u in 0..300u32 {
        let v = match u {
            0..=39 => 0.0,
            40..=99 => 0.8,
            100..=169 => 2.0,
            _ => (300 - u) as f32 * 0.008,
        };
        i.set_float(speed, v);
        i.set_float(aiming, (u as f32 - 20.0) * 0.05);
        let a = u as f32 * 0.05;
        i.set_float(ax, 1.3 * cos(a));
        i.set_float(ay, 0.9 * sin(a));
        if u == 60 || u == 200 {
            i.set_trigger(fire);
        }
        if u == 140 {
            i.set_trigger(hop);
        }
        i.update(g, 1.0 / 60.0);
        let pose = i.pose(g);
        mix(&mut h[0], pose.digest());
        mix(&mut h[1], pose.fold(AnimLayers::AREF).0.digest());
        mix(&mut h[2], pose.fold(two).0.digest());
        inertial |= pose.samples().iter().any(|s| s.role == SampleRole::From);
        tri |= pose
            .samples()
            .iter()
            .filter(|s| s.layer == 1 && s.role == SampleRole::Pose)
            .count()
            == 3;
        let score = pose.len + if pose.layers[0].decay > 0.0 { 16 } else { 0 };
        if score > busiest.0 {
            busiest = (score, pose);
        }
        events += i
            .events()
            .iter()
            .filter(|e| e.id == EventId::from_name("muzzle"))
            .count() as u32;
    }
    mix(&mut h[0], i.digest());
    if events != 2 {
        return Err("anim layers: the upper layer's muzzle event did not fire twice");
    }
    if !inertial {
        return Err("anim layers: the hop's inertialized offset never showed");
    }
    if !tri {
        return Err("anim layers: the aim never blended a triangle of three clips");
    }
    if busiest.1.layer_count < 3 {
        return Err("anim layers: no pose held the base and both layers");
    }
    Ok((h, busiest.1, events, i.transitions))
}

/// Layered poses end to end (issue #112): the baked `anim/strider_layers`
/// graph plays the same poses on every target (and folds the same for each
/// tier: [`ANIM_LAYERS_HASH`]); the renderer poses the busiest one with the
/// joints of its tier ([`ANIM_LAYERS_JOINTS`]) through its pose table; the
/// layered frame differs from the folded one where the tier keeps layers
/// (and equals it on the base N64); the hardware T&L draws it like the CPU.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn anim_layers(host: &mut dyn GroupHost) -> Result<AnimLayersReport, &'static str> {
    let r = anim_layers_measure(host)?;
    if r.hash != ANIM_LAYERS_HASH {
        return Err("anim layers: pose hashes differ from the PC's (ANIM_LAYERS_HASH)");
    }
    if r.joints != ANIM_LAYERS_JOINTS[r.tier] {
        return Err("anim layers: the renderer's joints differ from the PC's (ANIM_LAYERS_JOINTS)");
    }
    Ok(r)
}

/// [`anim_layers`] without the pinned values (the PC test prints them).
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn anim_layers_measure(host: &mut dyn GroupHost) -> Result<AnimLayersReport, &'static str> {
    use trino_core::anim::AnimLayers;
    let (hash, busiest, events, transitions) = {
        let (_, platform) = host.parts();
        let bytes = platform
            .group_blob(STRIDER_LAYERS)
            .ok_or("anim layers: anim/strider_layers blob missing")?;
        let g = trino_core::AnimGraph::parse(bytes)
            .map_err(|_| "anim layers: anim/strider_layers does not parse")?;
        if g.model() != STRIDER.0 || g.layer_count() != 2 {
            return Err("anim layers: anim/strider_layers is not the strider's two-layer graph");
        }
        let a = anim_layers_run(&g)?;
        if anim_layers_run(&g)?.0 != a.0 {
            return Err("anim layers: the same script gave other hashes");
        }
        a
    };
    let (renderer, _) = host.parts();
    let caps = renderer.caps().anim_layers;
    let tier = match caps {
        AnimLayers::AREF => 0,
        AnimLayers {
            layers: 2,
            clips: 6,
        } => 1,
        _ => 2,
    };
    // The table's pose: its slot, the joints the renderer poses.
    renderer.begin_frame(LAYERS_CLEAR);
    let anim = renderer.push_pose(&busiest);
    let mut world = [trino_core::Mat34::IDENTITY; trino_core::MAX_JOINTS];
    let n = renderer.pose_joints(STRIDER, &anim, &mut world);
    renderer.end_frame();
    if n == 0 {
        return Err("anim layers: the renderer can't say how it poses the strider");
    }
    if (anim.pose == 0) != busiest.fold(caps).0.fits_ref() {
        return Err("anim layers: the pose table slot does not follow Caps::anim_layers");
    }
    let mut joints: u32 = 0x811c_9dc5;
    for w in &world[..n] {
        for r in &w.m {
            for v in r {
                for b in (trino_core::math3d::to_i32(v * 1024.0) as u32).to_le_bytes() {
                    joints ^= b as u32;
                    joints = joints.wrapping_mul(0x0100_0193);
                }
            }
        }
    }
    let mut layered = [Color::BLACK; 96];
    let mut folded = [Color::BLACK; 96];
    let probed = layers_grid(renderer, &busiest, true, &mut layered)
        && layers_grid(renderer, &busiest, false, &mut folded);
    let st = renderer.stats();
    if st.not_loaded > 0 || st.tris + st.tnl.rsp_tris + st.tnl.gpu_tris + st.tnl.pc_gpu_tris == 0 {
        return Err("anim layers: the strider drew nothing");
    }
    if probed && (layered == folded) != (tier == 0) {
        return Err("anim layers: the layered frame is the folded one (layers) or not (base N64)");
    }
    // The hardware T&L (the N64's RSP, the PC's GPU path) against the CPU.
    let parity = if host.set_hardware_tnl(false) {
        let mut cpu = [Color::BLACK; 96];
        let ok = layers_grid(host.parts().0, &busiest, true, &mut cpu);
        host.set_hardware_tnl(true);
        let mut hw = [Color::BLACK; 96];
        let ok = ok && layers_grid(host.parts().0, &busiest, true, &mut hw);
        ok.then(|| {
            let far = |a: u8, b: u8| a.abs_diff(b) > 40;
            cpu.iter()
                .zip(&hw)
                .filter(|(a, b)| far(a.r, b.r) || far(a.g, b.g) || far(a.b, b.b))
                .count() as u32
        })
    } else {
        None
    };
    if parity.is_some_and(|p| p > 3) {
        return Err("anim layers: the hardware T&L posed the layered strider unlike the CPU");
    }
    // The cost: a layered draw against the folded one, one a frame. The
    // base N64 folds every pose into an AnimRef: nothing to time.
    let (renderer, platform) = host.parts();
    let us_per_draw = if tier == 0 {
        0
    } else {
        let folded_us = layers_time(renderer, platform, &busiest, false);
        ((layers_time(renderer, platform, &busiest, true) - folded_us) / 16) as i32
    };
    Ok(AnimLayersReport {
        hash,
        joints,
        tier,
        slot: anim.pose,
        events,
        transitions,
        probed,
        parity,
        us_per_draw,
    })
}

/// One `anim layers` frame: the busiest pose through the renderer's table
/// (`layered`) or as its folded `AnimRef`.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn layers_frame(renderer: &mut dyn Renderer, pose: &trino_core::anim::AnimPose, layered: bool) {
    renderer.begin_frame(LAYERS_CLEAR);
    renderer.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 1.1, 2.6),
        target: Vec3::new(0.0, 0.95, 0.0),
        fov_y: 1.0,
        ..Camera3::DEFAULT
    });
    renderer.set_light(&DEFAULT_LIGHT);
    let anim = if layered {
        renderer.push_pose(pose)
    } else {
        pose.to_ref()
    };
    renderer.draw_model(
        STRIDER,
        &Transform3 {
            position: Vec3::ZERO,
            rotation: Vec3::new(0.0, core::f32::consts::PI * 0.8, 0.0),
            scale: Vec3::ONE,
        },
        Material::VertexLit,
        &ModelParams {
            anim: Some(anim),
            ..ModelParams::DEFAULT
        },
    );
    renderer.end_frame();
}

const LAYERS_CLEAR: Color = Color::rgb(10, 14, 26);

/// The frame three times (the 3DS LCD is double-buffered), read back on a
/// grid over the strider; `false` where the backend can't read back.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn layers_grid(
    renderer: &mut dyn Renderer,
    pose: &trino_core::anim::AnimPose,
    layered: bool,
    out: &mut [Color; 96],
) -> bool {
    for _ in 0..3 {
        layers_frame(renderer, pose, layered);
    }
    let caps = *renderer.caps();
    let (w, h) = (caps.screen_width as u32, caps.screen_height as u32);
    for y in 0..8 {
        for x in 0..12 {
            match renderer.read_pixel(w / 4 + w * x / 24, h / 8 + h * 3 * y / 32) {
                Some(c) => out[(y * 12 + x) as usize] = c,
                None => return false,
            }
        }
    }
    true
}

/// CPU µs of 16 strider draws, one a frame (more a frame grow the N64's
/// batch buffers for good), layered or folded.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn layers_time(
    renderer: &mut dyn Renderer,
    platform: &mut dyn Platform,
    pose: &trino_core::anim::AnimPose,
    layered: bool,
) -> i64 {
    let mut total = 0i64;
    for k in 0..16 {
        renderer.begin_frame(LAYERS_CLEAR);
        renderer.set_light(&DEFAULT_LIGHT);
        let anim = if layered {
            renderer.push_pose(pose)
        } else {
            pose.to_ref()
        };
        let mm = trino_core::Mat34::from_rotation_scale_translation(
            Vec3::new(0.0, k as f32 * 0.3, 0.0),
            Vec3::ONE,
            Vec3::new(k as f32 * 0.01, 0.0, 0.0),
        );
        let t0 = platform.now_micros();
        renderer.draw_model_matrix(
            STRIDER,
            &mm,
            Material::VertexLit,
            &ModelParams {
                anim: Some(anim),
                ..ModelParams::DEFAULT
            },
        );
        total += platform.now_micros().saturating_sub(t0) as i64;
        renderer.end_frame();
    }
    total
}

#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn log_anim_layers(platform: &mut dyn Platform, r: &AnimLayersReport) {
    let mut line: TextBuf<192> = TextBuf::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "TRINO_STEP:anim layers hash={:08x} folds={:08x},{:08x} joints={:08x} tier={} slot={} \
             events={} parity={} {}\nTRINO_LAYER_COST: us_per_draw={}\n",
            r.hash[0],
            r.hash[1],
            r.hash[2],
            r.joints,
            r.tier,
            r.slot,
            r.events,
            r.parity.map_or(-1, |p| p as i32),
            if r.probed { "probed" } else { "drawn" },
            r.us_per_draw
        ),
    );
    platform.log(line.as_str());
}

#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn log_anim_graph(platform: &mut dyn Platform, r: &AnimGraphReport) {
    let mut line: TextBuf<128> = TextBuf::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "TRINO_STEP:anim graph data={:#010x} transitions={} events={} root_mm={} {}\n",
            r.hash,
            r.transitions,
            r.events,
            r.root_mm,
            if r.probed { "probed" } else { "drawn" }
        ),
    );
    platform.log(line.as_str());
}

/// The baked portal/cell demo (`scenes/interior.scene.ron`).
pub const INTERIOR: BlobId = BlobId::from_path("scenes/interior");

/// Portal visibility end to end: the interior scene baked by the pipeline,
/// parsed on the target, cells and portals rebuilt, masks computed from
/// two cameras in the first room, and the draw counts the backend saw.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn portals(
    renderer: &mut dyn Renderer,
    platform: &mut dyn Platform,
) -> Result<(), &'static str> {
    let bytes = platform
        .blob(INTERIOR)
        .ok_or("interior scene blob missing")?;
    let baked = BakedScene::parse(bytes).map_err(|_| "interior scene does not parse")?;
    let cells: Cells<4> = Cells::from_nodes(baked.nodes());
    if (cells.cell_count(), cells.portal_count()) != (3, 2) {
        return Err("interior: expected 3 cells and 2 portals");
    }
    let mut world: EntityStore<32> = EntityStore::new();
    world.spawn_iter(baked.nodes());
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let eye = Vec3::new(1.0, 1.6, 4.0);
    let mut models = |target: Vec3, cull: bool| {
        let camera = Camera3 {
            eye,
            target,
            fov_y: 1.05,
            ..Camera3::DEFAULT
        };
        let mask = if cull {
            cells.visible(&camera, screen)
        } else {
            u64::MAX
        };
        renderer.begin_frame(Color::BLACK);
        renderer.set_camera(&camera);
        renderer.set_light(&DEFAULT_LIGHT);
        world.draw_in(renderer, &trino_core::Mat34::IDENTITY, 0.0, eye, mask);
        renderer.end_frame();
        (mask & 0b111, renderer.stats().models)
    };
    // Down the doorways: every room is visible, nothing is culled.
    let east = Vec3::new(23.0, 1.4, 4.0);
    let (mask, through) = models(east, true);
    if mask != 0b111 || through != models(east, false).1 {
        return Err("portals: the doorway chain should show all three rooms");
    }
    // Facing the back wall: rooms B and C (3 models each) are skipped.
    let west = Vec3::new(-10.0, 1.6, 4.0);
    let (mask, away) = models(west, true);
    let all = models(west, false).1;
    if mask != 0b001 || all - away != 6 {
        return Err("portals: facing away should cull the two far rooms");
    }
    Ok(())
}

/// The hardware-tier probe scene (`[scenes.selftest-tier]`, issue #54): one
/// card, drawn with [`TIER_CARD`] in the expanded tiers' variant.
pub const TIER_SCENE: BlobId = BlobId::from_path("scenes/selftest-tier");
/// A model only the expanded tiers' data has (`platforms = ["n64_expanded",
/// "n3ds_new"]`): in the ROM / app, loaded on that hardware only.
pub const TIER_CARD: ModelId = ModelId::from_path("models/selftest_tier_card");
/// Sparks capped 4, and 6 on the expanded tiers
/// (`[particles.selftest-tier-sparks]`).
pub const TIER_SPARKS: BlobId = BlobId::from_path("particles/selftest-tier-sparks");

/// What [`hw_tier`] found: the hardware's tier and the tier the loaded data
/// was resolved for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TierReport {
    /// [`Platform::hw_tier`] (the renderer's caps agree).
    pub tier: HwTier,
    /// The tier the probe scene, the sparks and the tier-only model were
    /// loaded for: the hardware's on a console, the base one on the PC and
    /// the Web, whose one bake serves every simulated tier.
    pub data: HwTier,
    pub ram_bytes: u32,
    pub cpu_cores: u8,
    /// The tier sparks' baked cap.
    pub sparks: u16,
}

/// The hardware tier (issue #54, ADR 0020): the platform's answer and the
/// renderer's caps agree and are that tier's table (an expanded tier adds
/// RAM or cores, never takes them); the data the build loaded is one
/// tier's throughout — the probe scene's card, the tier sparks' cap and the
/// tier-only model are all base or all expanded — and never the expanded
/// tier's on base hardware. `cargo xtask test n64|3ds` then holds `data` to
/// what the emulator ran (the `TRINO_STEP:hw tier` line).
pub fn hw_tier(
    renderer: &mut dyn Renderer,
    platform: &mut dyn Platform,
) -> Result<TierReport, &'static str> {
    let caps = *renderer.caps();
    let tier = platform.hw_tier();
    if caps.hw_tier != tier {
        return Err("hw tier: the renderer's caps and the platform disagree");
    }
    let table = caps.with_tier(tier);
    if (table.ram_bytes, table.cpu_cores, table.cpu_mhz)
        != (caps.ram_bytes, caps.cpu_cores, caps.cpu_mhz)
        || (table.crowd_percent, table.particle_percent)
            != (caps.crowd_percent, caps.particle_percent)
    {
        return Err("hw tier: the caps are not the tier's table");
    }
    let base = caps.base();
    if caps.ram_bytes < base.ram_bytes || caps.cpu_cores < base.cpu_cores {
        return Err("hw tier: an expanded tier with less than the base console");
    }
    // The probe scene: the card it draws says which tier it resolved for.
    let bytes = platform
        .blob(TIER_SCENE)
        .ok_or("hw tier: probe scene blob missing")?;
    let scene = BakedScene::parse(bytes).map_err(|_| "hw tier: probe scene does not parse")?;
    let data = match scene.find("probe").and_then(|n| n.model) {
        Some(CARD) => HwTier::Base,
        Some(TIER_CARD) => HwTier::Expanded,
        _ => return Err("hw tier: the probe draws neither card"),
    };
    if data.is_expanded() && !tier.is_expanded() {
        return Err("hw tier: the expanded tier's data on base hardware");
    }
    let sparks = platform
        .blob(TIER_SPARKS)
        .ok_or("hw tier: tier sparks blob missing")?;
    let fx = Effect::parse(sparks).map_err(|_| "hw tier: tier sparks do not parse")?;
    if fx.max != if data.is_expanded() { 6 } else { 4 } {
        return Err("hw tier: the sparks' cap is another tier's");
    }
    // The tier-only model draws exactly where the expanded data is loaded.
    renderer.begin_frame(Color::BLACK);
    renderer.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 0.0, -2.0),
        target: Vec3::ZERO,
        fov_y: 1.0,
        ..Camera3::DEFAULT
    });
    renderer.set_light(&DEFAULT_LIGHT);
    renderer.draw_model(
        TIER_CARD,
        &Transform3::default(),
        Material::VertexLit,
        &ModelParams::DEFAULT,
    );
    renderer.end_frame();
    if (renderer.stats().models == 1) != data.is_expanded() {
        return Err("hw tier: the tier-only model is loaded on the wrong tier");
    }
    Ok(TierReport {
        tier,
        data,
        ram_bytes: caps.ram_bytes,
        cpu_cores: caps.cpu_cores,
        sparks: fx.max,
    })
}

/// `TRINO_STEP:hw tier expanded ram=8M cores=1 data=expanded sparks=6`.
pub fn log_tier(platform: &mut dyn Platform, t: &TierReport) {
    let mut line: TextBuf<96> = TextBuf::new();
    let ram = if t.ram_bytes == u32::MAX {
        0
    } else {
        t.ram_bytes >> 20
    };
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "TRINO_STEP:hw tier {} ram={ram}M cores={} data={} sparks={}\n",
            t.tier.key(),
            t.cpu_cores,
            t.data.key(),
            t.sparks
        ),
    );
    platform.log(line.as_str());
}

/// The painted-mask probe (issue #372, ADR 0128).
pub const PAINT_SCENE: BlobId = BlobId::from_path("scenes/selftest-paint");

/// Two cards of one model, the second painted with full dirt: every target
/// shows it darker (a console draws its own copy of the model, the PC and the
/// Web the one model under the instance's mask). `false`: no read back here.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn painted_masks(
    renderer: &mut dyn Renderer,
    platform: &mut dyn Platform,
) -> Result<bool, &'static str> {
    let bytes = platform
        .blob(PAINT_SCENE)
        .ok_or("paint: probe scene blob missing")?;
    let scene = BakedScene::parse(bytes).map_err(|_| "paint: probe scene does not parse")?;
    let mut nodes = scene.nodes();
    let (Some(plain), Some(painted)) = (nodes.next(), nodes.next()) else {
        return Err("paint: the probe scene has no two cards");
    };
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -2.0),
        target: Vec3::ZERO,
        fov_y: 1.0,
        ..Camera3::DEFAULT
    };
    // Several identical frames: the 3DS LCD is double-buffered.
    for _ in 0..3 {
        renderer.begin_frame(Color::BLACK);
        renderer.set_camera(&camera);
        renderer.set_light(&DEFAULT_LIGHT);
        // The scene's masks ride on its nodes: `draw_nodes` hands each to the
        // renderer. A console's are in its copy of the model, and it draws the
        // two cards by hand: `draw_nodes` would be 15 KB more of the base
        // console's RAM for this step alone.
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        trino_core::scene::draw_nodes(
            renderer,
            &[plain, painted],
            &Mat34::IDENTITY,
            0.0,
            camera.eye,
        );
        #[cfg(any(target_os = "none", target_os = "horizon"))]
        for node in [plain, painted] {
            if let Some(model) = node.model {
                renderer.draw_model_matrix(model, &node.matrix, Material::VertexLit, &node.params);
            }
        }
        renderer.end_frame();
    }
    if renderer.stats().models != 2 {
        return Err("paint: a card was not drawn");
    }
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let mut seen = [0u32; 2];
    for (sum, x) in seen.iter_mut().zip([-0.7f32, 0.7]) {
        // One quadrant of the card's face, off its seams.
        let at = Vec3::new(x + 0.25, 0.25, -0.05);
        let Some(at) = camera.world_to_screen(at, screen) else {
            return Err("paint: the probe projects behind the camera");
        };
        let Some(c) = renderer.read_pixel(at.x as u32, at.y as u32) else {
            return Ok(false);
        };
        *sum = c.r as u32 + c.g as u32 + c.b as u32;
    }
    if !reads_painted(seen[0], seen[1]) {
        return Err("paint: the painted card is not darker than the plain one");
    }
    Ok(true)
}

/// Whether the probe's two sums of red, green and blue are a plain card and a
/// painted one: darker, and not black, which a card that never drew would be.
fn reads_painted(plain: u32, painted: u32) -> bool {
    plain >= 100 && painted * 4 < plain * 3 && painted * 5 >= plain
}

#[cfg(test)]
mod paint_probe_tests {
    #[test]
    fn a_black_or_a_plain_card_is_not_the_painted_one() {
        let reads = super::reads_painted;
        assert!(reads(600, 260));
        assert!(!reads(600, 0), "black");
        assert!(!reads(600, 600), "plain");
        assert!(!reads(0, 0), "nothing drawn");
    }
}

/// What [`quality`] found (issue #55).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QualityReport {
    pub preset: QualityPreset,
    /// The console's own preset: no host reports one
    /// ([`Platform::quality_info`] is `None`).
    pub fixed: bool,
    /// [`Renderer::lod_bias`] × 100.
    pub lod_pct: u16,
    /// The sparks' cap after the quality's particle scale.
    pub particles: usize,
}

/// The quality preset (issue #55). A console's is fixed and scales nothing:
/// `Low` on the N64 (with or without the Expansion Pak) and the 3DS,
/// `Medium` on the New 3DS ([`QualitySettings::console`]); `set_quality`
/// changes nothing, no preset table is offered, the renderer's LOD bias is
/// 1 and the particle caps stay the baked ones. A host that manages the
/// quality (the PC's native profile, the Web) reports it and offers its
/// presets; its renderer applies the LOD bias, its particle scale holds.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn quality(
    renderer: &mut dyn Renderer,
    platform: &mut dyn Platform,
) -> Result<QualityReport, &'static str> {
    let q = platform.quality();
    if q.clamped() != q {
        return Err("quality: settings out of their ranges");
    }
    let bytes = platform
        .blob(SPARKS)
        .ok_or("quality: effect blob missing")?;
    let fx = Effect::parse(bytes).map_err(|_| "quality: effect does not parse")?;
    let mut sparks: ParticleSystem<32> = ParticleSystem::from_effect(&fx, 3);
    sparks.scale_limit(q.particle_scale);
    sparks.burst(100);
    if sparks.len() != q.particle_cap(fx.max as usize).min(32) {
        return Err("quality: the particle scale does not hold");
    }
    let fixed = platform.quality_info().is_none();
    let bias = renderer.lod_bias();
    if fixed {
        if q != QualitySettings::console(renderer.caps()) {
            return Err("quality: not the console's fixed preset");
        }
        if q.render_scale != 1.0 || q.dynamic_resolution.is_some() || q.particle_scale != 1.0 {
            return Err("quality: a console's preset scales something");
        }
        platform.set_quality(QualitySettings::ULTRA);
        if platform.quality() != q {
            return Err("quality: set_quality changed a console's preset");
        }
        if platform.quality_preset(QualityPreset::Low).is_some() {
            return Err("quality: a console offers presets");
        }
        if bias != 1.0 {
            return Err("quality: a console's renderer biases its LODs");
        }
    } else {
        if platform.quality_preset(QualityPreset::Low).is_none() {
            return Err("quality: the host offers no presets");
        }
        if (bias - q.lod_bias).abs() > 1e-3 {
            return Err("quality: the renderer's LOD bias is not the quality's");
        }
    }
    Ok(QualityReport {
        preset: q.preset,
        fixed,
        lod_pct: (bias * 100.0 + 0.5) as u16,
        particles: sparks.len(),
    })
}

/// `TRINO_STEP:quality low fixed lod=100 particles=4`.
pub fn log_quality(platform: &mut dyn Platform, q: &QualityReport) {
    let mut line: TextBuf<96> = TextBuf::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "TRINO_STEP:quality {} {} lod={} particles={}\n",
            q.preset.key(),
            if q.fixed { "fixed" } else { "hosted" },
            q.lod_pct,
            q.particles
        ),
    );
    platform.log(line.as_str());
}

// ---------------------------------------------------------------------------
// Clock, rumble, actions and images (Bongo-Kart #180, #182, #183; ADR 0045).

/// What [`clock_rumble_input`] found.
#[derive(Clone, Copy, Debug)]
pub struct ClockRumbleInput {
    /// `Platform::unix_seconds`, or `None` where the target has no clock.
    pub clock: Option<u64>,
    pub rumble: trino_core::RumbleSupport,
    /// `Platform::rebind_key` took a key (PC with input, the Web).
    pub rebind: bool,
    /// `Platform::save_image` kept the picture (`Unsupported` on consoles).
    pub image: bool,
}

/// Step `clock rumble input` (Bongo-Kart #180, #182, #183):
///
/// - **Clock:** the calendar math on this CPU (a known date both ways), and
///   the platform's wall clock, when it has one: after 2000, not running
///   backwards, its date fields a round trip.
/// - **Rumble:** where the target can rumble at all, a request reads back
///   scaled by the player's setting (50 % here) and a zero request stops it;
///   where it can't, nothing is kept (no placebo).
/// - **Actions:** an `ActionMap` swap, the next-press helper and the save
///   block, in this target's integer and byte order.
/// - **Keys and images:** `rebind_key` only where there is input to rebind,
///   undone at once; `save_image` keeps a 2×2 picture or says `Unsupported`.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn clock_rumble_input(platform: &mut dyn Platform) -> Result<ClockRumbleInput, &'static str> {
    use trino_core::actions::ActionBinding;
    use trino_core::clock::{Civil, civil_from_unix, unix_from_civil};
    use trino_core::{
        ActionMap, Button, Key, RgbaImage, Rumble, RumbleSupport, SaveError, pressed_key,
    };

    // 1. Calendar math: 2026-11-24 12:34:56, a Tuesday.
    let c = civil_from_unix(1_795_523_696);
    if (c.year, c.month, c.day, c.hour, c.min, c.sec, c.weekday) != (2026, 11, 24, 12, 34, 56, 2)
        || unix_from_civil(&Civil {
            year: 2000,
            month: 2,
            day: 29,
            ..Civil::default()
        }) != Some(951_782_400)
    {
        return Err("clock: the calendar math is wrong on this target");
    }
    let clock = platform.unix_seconds();
    if let Some(t) = clock {
        if t < 946_684_800 {
            return Err("clock: the wall clock reads before 2000");
        }
        let again = platform.unix_seconds().unwrap_or(0);
        if again < t || again > t + 5 {
            return Err("clock: the wall clock ran backwards or jumped");
        }
        if unix_from_civil(&civil_from_unix(t)) != Some(t) {
            return Err("clock: the wall clock's date doesn't round-trip");
        }
    }

    // 2. Rumble, scaled by the player's setting.
    let rumble = platform.rumble_support(0);
    let saved = platform.access();
    platform.set_access(trino_core::AccessSettings {
        rumble: 50,
        ..saved
    });
    platform.rumble(0, 1.0, 0.5, 200);
    let got = platform.rumble_state(0);
    platform.rumble(0, 0.0, 0.0, 0);
    let stopped = platform.rumble_state(0);
    platform.set_access(saved);
    let want = if rumble == RumbleSupport::Unsupported {
        Rumble::OFF
    } else {
        Rumble {
            low: 0.5,
            high: 0.25,
        }
    };
    if got != want {
        return Err("rumble: the state isn't the request at the player's setting");
    }
    if stopped != Rumble::OFF {
        return Err("rumble: a zero request didn't stop the motors");
    }

    // 3. Actions: a swap, the next press, the save block.
    let defaults = [
        ActionBinding::key(Key::W).or_button(Button::A),
        ActionBinding::key(Key::Space).or_button(Button::R),
    ];
    let mut map = ActionMap::new(defaults);
    if map.rebind_key(0, 0, Key::Space) != Some(1) || map.binding(1).keys[0] != Some(Key::W) {
        return Err("actions: taking another action's key didn't swap");
    }
    let mut now = InputState::default();
    now.set_key(Key::J, true);
    now.set_key(Key::Escape, true);
    if pressed_key(&now, &InputState::default(), &[Key::Escape]) != Some(Key::J) {
        return Err("actions: the next press isn't the first new key");
    }
    let mut block = [0u8; ActionMap::<2>::save_len()];
    let mut back = ActionMap::new(defaults);
    if map.write_save(&mut block) != Some(10) || !back.read_save(&block) || back != map {
        return Err("actions: the save block doesn't round-trip");
    }
    if block[2..6] != [Key::Space as u8, 0xff, Button::A as u8, 0xff] {
        return Err("actions: the save block's bytes differ on this target");
    }

    // 4. Keys and images.
    let rebind = platform.rebind_key(0, Button::A, Key::J);
    if rebind {
        platform.reset_bindings();
    } else if platform.rebind_key(0, Button::A, Key::Escape) {
        return Err("keys: Escape was bound");
    }
    if rebind && platform.input_info().is_none() {
        return Err("keys: a key was bound on a target without bindings");
    }
    let px = [
        255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 128,
    ];
    let img = RgbaImage::new(2, 2, &px).ok_or("image: a 2x2 picture is invalid")?;
    let image = match platform.save_image("selftest", &img) {
        Ok(()) => true,
        Err(SaveError::Unsupported) => false,
        Err(_) => return Err("image: save_image failed"),
    };
    if platform.save_image("../x", &img).is_ok() {
        return Err("image: a name with a folder was kept");
    }
    Ok(ClockRumbleInput {
        clock,
        rumble,
        rebind,
        image,
    })
}

/// `TRINO_STEP:clock rumble input ok clock=<date|none> rumble=<support>
/// rebind=<0|1> image=<0|1>` (the date as `YYYY-MM-DDTHH:MM`).
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn log_clock_rumble_input(platform: &mut dyn Platform, r: &ClockRumbleInput) {
    let mut b = [0u8; 16];
    let date: &[u8] = match r.clock {
        Some(t) => {
            let c = trino_core::clock::civil_from_unix(t);
            let fields = [
                (c.year as u32, 4, b'-'),
                (c.month as u32, 2, b'-'),
                (c.day as u32, 2, b'T'),
                (c.hour as u32, 2, b':'),
                (c.min as u32, 2, 0),
            ];
            let mut i = 0;
            for (v, width, sep) in fields {
                let mut d = 1;
                for _ in 1..width {
                    d *= 10;
                }
                while d > 0 {
                    b[i] = b'0' + (v / d % 10) as u8;
                    i += 1;
                    d /= 10;
                }
                if sep != 0 {
                    b[i] = sep;
                    i += 1;
                }
            }
            &b[..i]
        }
        None => b"none",
    };
    let rumble = match r.rumble {
        trino_core::RumbleSupport::Unsupported => "unsupported",
        trino_core::RumbleSupport::Disconnected => "disconnected",
        trino_core::RumbleSupport::Ready => "ready",
    };
    let mut line: TextBuf<128> = TextBuf::new();
    for part in [
        "TRINO_STEP:clock rumble input ok clock=",
        core::str::from_utf8(date).unwrap_or("?"),
        " rumble=",
        rumble,
        if r.rebind { " rebind=1" } else { " rebind=0" },
        if r.image { " image=1\n" } else { " image=0\n" },
    ] {
        let _ = core::fmt::Write::write_str(&mut line, part);
    }
    platform.log(line.as_str());
}

// ---------------------------------------------------------------------------
// Host services (issue #200): display density, quitting, opening an address.

/// What [`host_services`] found.
#[derive(Clone, Copy, Debug)]
pub struct HostServices {
    /// `Platform::display_density` is exactly 1 (every console, a PC window
    /// at 100 %).
    pub density_is_one: bool,
    pub can_quit: bool,
    pub can_open_url: bool,
}

/// Step `host services` (issue #200):
///
/// - **Density:** a finite number in `density::MIN..=MAX`, and exactly 1 on a
///   console. The size helper does its arithmetic the same on this CPU.
/// - **Addresses:** the pure check refuses what a launcher could misread and
///   takes a plain `https` address on this CPU; `open_url` answers a bad
///   address `Invalid` where it can open one and `Unsupported` where it
///   can't, and **a console never opens a good one**. A good address is not
///   tried elsewhere: the PC and the browsers would open a real tab (the
///   Web's gesture rule has its own browser step, `apps/web`).
/// - **Quitting:** `request_quit` is called only where `can_quit` is false,
///   where it must do nothing (the next line runs).
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn host_services(platform: &mut dyn Platform) -> Result<HostServices, &'static str> {
    use trino_core::OpenUrlError as E;
    use trino_core::density::{MAX, MIN, picture_px};
    use trino_core::trace::TracePlatform;
    use trino_core::url::check;

    let console = matches!(
        platform.trace_platform(),
        TracePlatform::N64 | TracePlatform::N3ds
    );
    let density = platform.display_density();
    // Written so a NaN fails it, with no `is_nan` call to pull in.
    if density.partial_cmp(&MIN).is_none_or(|o| o.is_lt()) || density > MAX {
        return Err("density: display_density is not a number in range");
    }
    if console && density != 1.0 {
        return Err("density: a console's display_density isn't 1");
    }
    if picture_px(44.0, 2.0, 2) != 44.0 || picture_px(44.0, 1.5, 1) != 66.0 {
        return Err("density: picture_px is wrong on this target");
    }

    if check("https://example.com/form?a=1&b=2#x").is_err() || check("HTTP://example.com").is_err()
    {
        return Err("url: a plain address was refused on this target");
    }
    for bad in [
        "",
        "ftp://example.com/",
        "javascript:alert(1)",
        "https://example.com/a b",
        "https://user@example.com/",
        "https://",
    ] {
        if check(bad) != Err(E::Invalid) {
            return Err("url: a bad address passed the check on this target");
        }
    }
    let can_open_url = platform.can_open_url();
    let want = if can_open_url {
        E::Invalid
    } else {
        E::Unsupported
    };
    if platform.open_url("javascript:alert(1)") != Err(want) {
        return Err("url: open_url answered a bad address wrongly");
    }
    if console && (can_open_url || platform.open_url("https://example.com/") != Err(E::Unsupported))
    {
        return Err("url: a console claims it can open an address");
    }

    let can_quit = platform.can_quit();
    if console && can_quit {
        return Err("quit: a console claims it can quit");
    }
    if !can_quit {
        platform.request_quit();
    }
    Ok(HostServices {
        density_is_one: density == 1.0,
        can_quit,
        can_open_url,
    })
}

/// `TRINO_STEP:host services ok density=<1|other> quit=<0|1> url=<0|1>`.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn log_host_services(platform: &mut dyn Platform, r: &HostServices) {
    let mut line: TextBuf<96> = TextBuf::new();
    for part in [
        "TRINO_STEP:host services ok density=",
        if r.density_is_one { "1" } else { "other" },
        if r.can_quit { " quit=1" } else { " quit=0" },
        if r.can_open_url {
            " url=1\n"
        } else {
            " url=0\n"
        },
    ] {
        let _ = core::fmt::Write::write_str(&mut line, part);
    }
    platform.log(line.as_str());
}

// ---------------------------------------------------------------------------
// Asset groups (issue #56): `Platform::load_group` / `unload_group`.

/// `[groups.selftest_level]`: the card, its texture and a blob.
pub const LEVEL: trino_core::GroupId = trino_core::GroupId::from_name("selftest_level");
/// `[groups.selftest_level2]`: the same texture (shared), a sound and a
/// blob of its own (the N64 compresses it at level 2: aPLib).
pub const LEVEL2: trino_core::GroupId = trino_core::GroupId::from_name("selftest_level2");
pub const LEVEL_TILE: SpriteId = SpriteId::from_path("sprites/selftest_level_tile");
pub const LEVEL_CARD: ModelId = ModelId::from_path("models/selftest_level_card");
pub const LEVEL_BLOB: BlobId = BlobId::from_path("blobs/selftest_level");
pub const LEVEL_BLOB_CONTENT: &[u8] = b"trino-group-ok\n";
pub const LEVEL2_BLOB: BlobId = BlobId::from_path("blobs/selftest_level2");

/// What the `asset groups` check drives: the backends and the host's loader
/// (`trino_runner_pc::GroupLoader::pump` on the PC, the console hosts' own
/// pump), one call per frame, before the game's update.
pub trait GroupHost {
    fn parts(&mut self) -> (&mut dyn Renderer, &mut dyn Platform);
    fn pump(&mut self);
    /// How far the heap may sit above its baseline after an unload: what
    /// the backend's own bookkeeping grows by while frames go by (the
    /// consoles: none to speak of; wgpu's trackers grow a few KB per
    /// thousand frames even without loads).
    fn heap_tolerance(&self) -> u32 {
        8 * 1024
    }
    /// Turn the backend's hardware T&L (the N64's RSP, the PC's GPU path)
    /// on or off for a parity check; `false` when it has no such switch for
    /// skinned draws (the 3DS poses them on the CPU).
    fn set_hardware_tnl(&mut self, _on: bool) -> bool {
        false
    }
    /// Lend `bytes` of heap to `f` with the platform, freed when it returns
    /// (the `entity layout` step's cells, `crate::entity_layout`); `false`
    /// when the host can't spare them. Every host that runs [`anim_steps`]
    /// lends: only the largest count may go without (`skipped=heap`).
    fn with_scratch(
        &mut self,
        _bytes: usize,
        _f: &mut crate::entity_layout::ScratchFn<'_>,
    ) -> bool {
        false
    }
}

/// Frames a group may take to load before the check gives up.
const LOAD_FRAMES: u32 = 600;

/// One frame as a game's loading screen draws it: a bar of `percent`, the
/// host's loader step first.
fn loading_frame(host: &mut dyn GroupHost, percent: u8) {
    host.pump();
    let (renderer, _) = host.parts();
    let caps = *renderer.caps();
    let (w, h) = (caps.screen_width as f32, caps.screen_height as f32);
    renderer.begin_frame(Color::BLACK);
    let full = w * 0.6;
    renderer.fill_rect(
        Rect::new(w * 0.2, h * 0.5, full, 8.0),
        Color::rgb(60, 60, 60),
    );
    let done = full * percent as f32 / 100.0;
    renderer.fill_rect(
        Rect::new(w * 0.2, h * 0.5, done, 8.0),
        Color::rgb(80, 220, 120),
    );
    renderer.end_frame();
}

/// Load `group` behind a loading bar: progress never goes back, and it ends
/// `Ready` within [`LOAD_FRAMES`]. Returns the frames it took.
pub(crate) fn load_until_ready(
    host: &mut dyn GroupHost,
    group: trino_core::GroupId,
) -> Result<u32, &'static str> {
    let mut last = 0u8;
    for frame in 0..LOAD_FRAMES {
        let state = host.parts().1.load_group(group);
        match state {
            trino_core::LoadState::Ready => return Ok(frame),
            trino_core::LoadState::Failed => return Err("asset groups: a group failed to load"),
            trino_core::LoadState::Loading { progress } => {
                if progress < last {
                    return Err("asset groups: load progress went back");
                }
                last = progress;
                loading_frame(host, progress);
            }
            trino_core::LoadState::Unloaded => {
                return Err("asset groups: load_group left the group unloaded");
            }
        }
    }
    Err("asset groups: a group never got ready")
}

/// Draw the level's tile (8x: 128x128, its four quadrants) and card; the
/// frame's `not_loaded` count and, where `read_pixel` works, the tile's
/// top-left quadrant (red) or `None`.
fn draw_level(host: &mut dyn GroupHost) -> (u32, Option<Color>) {
    let (renderer, _) = host.parts();
    let caps = *renderer.caps();
    let (w, h) = (caps.screen_width as f32, caps.screen_height as f32);
    let tile = SpriteParams {
        scale: Vec2::new(8.0, 8.0),
        ..SpriteParams::DEFAULT
    };
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -3.0),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let mut not_loaded = 0;
    // Several identical frames: the 3DS LCD is double-buffered.
    for _ in 0..3 {
        renderer.begin_frame(Color::BLACK);
        renderer.set_camera(&camera);
        renderer.set_light(&DEFAULT_LIGHT);
        renderer.draw_model(
            LEVEL_CARD,
            &Transform3 {
                position: Vec3::new(1.2, 0.0, 0.0),
                ..Transform3::default()
            },
            Material::VertexLit,
            &ModelParams::DEFAULT,
        );
        renderer.draw_sprite(LEVEL_TILE, Vec2::new(w * 0.5 - 64.0, h * 0.5 - 64.0), &tile);
        renderer.end_frame();
        not_loaded = renderer.stats().not_loaded;
    }
    let probe = renderer.read_pixel((w * 0.5 - 32.0) as u32, (h * 0.5 - 32.0) as u32);
    (not_loaded, probe)
}

fn is_red(c: Option<Color>) -> bool {
    c.is_none_or(|c| c.r > 200 && c.g < 60 && c.b < 60)
}

/// The heap a backend reports (0 where it doesn't count).
fn heap_used(host: &mut dyn GroupHost) -> u32 {
    host.parts().1.memory().heap_used
}

/// What the `asset groups` step measured, for its log line.
#[derive(Clone, Copy, Debug, Default)]
pub struct GroupReport {
    /// Frames the first load took (behind the loading bar).
    pub load_frames: u32,
    /// Bytes the level's assets took (`MemoryReport::assets`).
    pub level_bytes: u32,
    /// Heap after the warm-up unload, and the most it was above that after
    /// any later unload.
    pub heap_baseline: u32,
    pub heap_drift: u32,
    /// Load/unload cycles of the soak, and its frames.
    pub cycles: u32,
    pub soak_frames: u32,
}

/// Asset groups end to end: an unloaded group's assets don't draw (counted
/// as `not_loaded`, never a crash) and its blob isn't there; `load_group`
/// reaches `Ready` behind a loading bar with progress that never goes back;
/// its sprite, card and blob are there and its bytes count in `memory()`;
/// a texture two groups share stays while either is loaded; an unloaded
/// group frees its memory (the heap back within the host's tolerance of the
/// warm-up baseline); an unknown group fails. Then `soak_frames` frames of
/// load/unload cycles (fragmentation): the heap never drifts from the
/// baseline and the group still loads at the end.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn asset_groups(
    host: &mut dyn GroupHost,
    soak_frames: u32,
) -> Result<GroupReport, &'static str> {
    let tolerance = host.heap_tolerance();
    let mut report = GroupReport::default();
    let unknown = trino_core::GroupId::from_name("selftest_no_such_group");
    {
        let (_, platform) = host.parts();
        if platform.load_group(trino_core::GroupId::BOOT) != trino_core::LoadState::Ready {
            return Err("asset groups: boot is not ready");
        }
        if platform.group_state(LEVEL) != trino_core::LoadState::Unloaded {
            return Err("asset groups: the level group is not in this build (or loaded at boot)");
        }
        if platform.group_blob(LEVEL_BLOB).is_some() {
            return Err("asset groups: an unloaded group's blob is there");
        }
        if platform.load_group(unknown) != trino_core::LoadState::Failed {
            return Err("asset groups: an unknown group did not fail");
        }
    }
    let (missing, _) = draw_level(host);
    if missing < 2 {
        return Err("asset groups: an unloaded group's draws were not counted as not_loaded");
    }
    let before = host.parts().1.memory();
    report.load_frames = load_until_ready(host, LEVEL)?;
    let after = host.parts().1.memory();
    report.level_bytes = after.assets().saturating_sub(before.assets());
    if report.level_bytes == 0 {
        return Err("asset groups: the loaded group's assets are not counted in memory()");
    }
    if host.parts().1.group_blob(LEVEL_BLOB) != Some(LEVEL_BLOB_CONTENT) {
        return Err("asset groups: the group's blob is missing or wrong");
    }
    let (missing, probe) = draw_level(host);
    if missing != 0 {
        return Err("asset groups: a ready group's assets did not draw");
    }
    if !is_red(probe) {
        return Err("asset groups: the group's sprite drew the wrong color");
    }
    // The shared texture survives the first group's unload.
    load_until_ready(host, LEVEL2)?;
    if host.parts().1.group_blob(LEVEL2_BLOB) != Some(LEVEL_BLOB_CONTENT) {
        return Err("asset groups: the second group's blob is missing or wrong");
    }
    host.parts().1.unload_group(LEVEL);
    if host.parts().1.group_state(LEVEL) != trino_core::LoadState::Unloaded {
        return Err("asset groups: unload_group left the group loaded");
    }
    host.pump();
    if host.parts().1.group_blob(LEVEL_BLOB).is_some() {
        return Err("asset groups: an unloaded group's blob is still there");
    }
    let (missing, probe) = draw_level(host);
    if missing != 1 || !is_red(probe) {
        return Err("asset groups: a texture both groups hold went with the first unload");
    }
    host.parts().1.unload_group(LEVEL2);
    host.pump();
    let (missing, _) = draw_level(host);
    if missing < 2 {
        return Err("asset groups: the last unload left the shared texture loaded");
    }
    let freed = host.parts().1.memory();
    if freed.assets() != before.assets() {
        return Err("asset groups: memory() still counts an unloaded group's assets");
    }
    // Warm-up done: everything the backends keep around exists now.
    loading_frame(host, 100);
    report.heap_baseline = heap_used(host);
    // The soak: what a game does between levels, one frame at a time (each
    // frame pumps the loader and draws, as a loading screen would).
    let mut cycle_frames = 0u32;
    while cycle_frames < soak_frames {
        let state = host.parts().1.load_group(LEVEL);
        match state {
            trino_core::LoadState::Ready => {
                host.parts().1.unload_group(LEVEL);
                loading_frame(host, 100);
                report.cycles += 1;
                let drift = heap_used(host).saturating_sub(report.heap_baseline);
                report.heap_drift = report.heap_drift.max(drift);
                if drift > tolerance {
                    return Err("asset groups: the heap grows over load/unload cycles");
                }
            }
            trino_core::LoadState::Loading { progress } => loading_frame(host, progress),
            _ => return Err("asset groups: a group failed during the soak"),
        }
        cycle_frames += 1;
    }
    report.soak_frames = cycle_frames;
    // After the soak (a fragmented heap would fail here) the group loads.
    load_until_ready(host, LEVEL)?;
    host.parts().1.unload_group(LEVEL);
    loading_frame(host, 100);
    if heap_used(host).saturating_sub(report.heap_baseline) > tolerance {
        return Err("asset groups: the heap did not return to its baseline after unload");
    }
    Ok(report)
}

/// The strider's group (`[groups.strider]`): the animation steps load it.
pub const STRIDER_GROUP: trino_core::GroupId = trino_core::GroupId::from_name("strider");

/// The animation steps (issue #65), with the strider's group loaded:
/// `anim graph` and `foot ik`. Returns the frames the load took. Hosts run
/// it last: the strider's load and unload in the middle of the run left the
/// base N64's heap too fragmented for the perf scenes' 45 KB copies.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn anim_steps(host: &mut dyn GroupHost) -> Result<u32, &'static str> {
    let before = heap_used(host);
    let frames = load_until_ready(host, STRIDER_GROUP)?;
    let loaded = heap_used(host);
    {
        let (renderer, platform) = host.parts();
        platform.log("TRINO_STEP:anim graph\n");
        let graph = anim_graph(renderer, platform)?;
        log_anim_graph(platform, &graph);
        platform.log("TRINO_STEP:foot ik\n");
        let ik = foot_ik(renderer, platform)?;
        log_foot_ik(platform, &ik);
        platform.log("TRINO_STEP:anim layers\n");
    }
    let layers = anim_layers(host)?;
    {
        let (_, platform) = host.parts();
        log_anim_layers(platform, &layers);
        platform.unload_group(STRIDER_GROUP);
        platform.log("TRINO_STEP:graph crowd\n");
        let crowd = crate::graph_crowd::run(platform)?;
        crate::graph_crowd::log(platform, &crowd);
        platform.log("TRINO_STEP:physics cells\n");
    }
    physics_cells(host)?;
    host.parts().1.log("TRINO_STEP:decals\n");
    match decals(host)? {
        true => host.parts().1.log("TRINO_STEP:decals ok\n"),
        false => host
            .parts()
            .1
            .log("TRINO_STEP:decals skipped (no read_pixel)\n"),
    }
    {
        host.parts().1.log("TRINO_STEP:door\n");
    }
    door(host)?;
    // Frames for the backends to free what the RSP or the GPU may still
    // read (the N64's grave keeps an unloaded mesh's copies 4 frames).
    for _ in 0..8 {
        loading_frame(host, 100);
    }
    // What an entity's layout costs a gameplay system (report only): last,
    // its cells' memory is lent and freed one at a time. Off in the N64's
    // default ROM (the feature's docs in Cargo.toml).
    #[cfg(feature = "entity-layout")]
    {
        host.parts().1.log("TRINO_STEP:entity layout\n");
        let layout = crate::entity_layout::run(&mut crate::entity_layout::Lend(host))?;
        crate::entity_layout::log(host.parts().1, &layout);
    }
    let after = heap_used(host);
    let mut line = TextBuf::<128>::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!("TRINO_STEP:anim steps heap before={before} loaded={loaded} after={after}\n"),
    );
    host.parts().1.log(line.as_str());
    Ok(frames)
}

/// The group of the `decals` step's scene.
pub const DECALS_GROUP: trino_core::GroupId = trino_core::GroupId::from_name("decals");

/// The house with an interior (`[scenes.door]`, issue #377).
pub const DOOR_SCENE: BlobId = BlobId::from_path("scenes/door");
/// `[groups.selftest_door]`: that scene's blob.
pub const DOOR_GROUP: trino_core::GroupId = trino_core::GroupId::from_name("selftest_door");
/// Every asset group the steps of this module load. A host that can't wait
/// for one inside a step (the browser answers no request during a task)
/// downloads them all first.
pub const STEP_GROUPS: [trino_core::GroupId; 7] = [
    LEVEL,
    LEVEL2,
    STRIDER_GROUP,
    REPLAY_GROUP,
    PHYSICS_GROUP,
    DECALS_GROUP,
    DOOR_GROUP,
];

/// The `decals` step (issue #373): the corner of two walls and a sill of
/// `scenes/selftest-decals`, and the one mesh the bake cut out of the three
/// for its mark, drawn as the scene's node draws it. Red where the mark is on
/// each face, the walls' gray above it. `false` where the frame can't be read
/// back.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn decals(host: &mut dyn GroupHost) -> Result<bool, &'static str> {
    load_until_ready(host, DECALS_GROUP)?;
    let read = decal_probe(host.parts().0);
    host.parts().1.unload_group(DECALS_GROUP);
    read
}

/// The `decals` step's picture, left on the screen for a host to keep
/// (`tests/golden/{n64,web}/decals_corner.png`); unload [`DECALS_GROUP`] after.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn decals_picture(host: &mut dyn GroupHost) -> Result<(), &'static str> {
    load_until_ready(host, DECALS_GROUP)?;
    decals_frames(host.parts().0, true);
    Ok(())
}

/// The picture's frames, with the mark or the walls alone: what a host times.
/// [`DECALS_GROUP`] must be loaded.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn decals_frames(renderer: &mut dyn Renderer, mark: bool) {
    decal_frame(renderer, mark, &[], &mut []);
}

/// Where [`decal_probe`] reads, from the screen's middle, in screen heights:
/// the mark on the front wall, the side wall, the sill's top and its front;
/// then the two walls above it.
const DECAL_PROBES: [(f32, f32); 6] = [
    (-0.001, -0.083),
    (0.096, -0.053),
    (0.019, 0.023),
    (0.049, 0.078),
    (-0.317, -0.28),
    (0.284, -0.353),
];

#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn decal_frame(
    renderer: &mut dyn Renderer,
    marked: bool,
    probes: &[(f32, f32)],
    out: &mut [Color],
) -> bool {
    // The bake's name for the mesh cut for `materials/selftest-decal` in the
    // cell `out` at order 0 (`products::gen_name`), written out: no
    // formatting in the base N64's image.
    let mark = ModelId::from_path("scenes/selftest_decals/gen/decal-8e5075d4");
    let wall = ModelId::from_path("models/selftest_decal_wall");
    let camera = Camera3 {
        eye: Vec3::new(0.5, 0.35, 1.7),
        target: Vec3::new(-0.3, -0.2, 0.2),
        ..probe_camera()
    };
    let light = Light {
        dir: Vec3::new(-0.45, -0.7, -0.55),
        ..DEFAULT_LIGHT
    };
    let scene = ProbeScene {
        camera,
        light: &light,
        post: None,
    };
    let front = Transform3::default();
    let side = Transform3 {
        position: Vec3::new(-0.6, 0.0, 2.1),
        rotation: Vec3::new(0.0, core::f32::consts::FRAC_PI_2, 0.0),
        ..Transform3::default()
    };
    let sill = Transform3 {
        position: Vec3::new(0.1, -0.3, 0.25),
        scale: Vec3::new(0.3, 0.05, 1.5),
        ..Transform3::default()
    };
    // The node's place: the middle of the mesh, on whole sixteenths.
    let at = Transform3 {
        position: Vec3::new(-0.3125, -0.25, 0.4375),
        ..Transform3::default()
    };
    let params = ModelParams {
        tint: Color::rgb(220, 30, 30),
        texture: Some(SpriteId::from_path("sprites/decals")),
        flags: trino_core::DrawFlags::DECAL
            .with(trino_core::DrawFlags::CLAMP)
            .with(trino_core::DrawFlags::BLEND),
        ..ModelParams::DEFAULT
    };
    let receiver = |at| ProbeDraw {
        model: wall,
        at,
        params: &ModelParams::DEFAULT,
    };
    let draws = [
        receiver(&front),
        receiver(&side),
        receiver(&sill),
        ProbeDraw {
            model: mark,
            at: &at,
            params: &params,
        },
    ];
    let draws = &draws[..3 + marked as usize];
    probe_frames(renderer, &scene, draws, probes, out)
}

#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn decal_probe(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    let (w, h) = (caps.screen_width as f32, caps.screen_height as f32);
    let mut probes = DECAL_PROBES;
    for p in &mut probes {
        *p = (w * 0.5 + p.0 * h, h * 0.5 + p.1 * h);
    }
    let mut seen = [Color::BLACK; 6];
    if !decal_frame(renderer, true, &probes, &mut seen) {
        return Ok(false);
    }
    let [front, side, top, edge, above, beside] = seen;
    for on in [front, side, top, edge] {
        if !(on.r as i32 > on.g as i32 + 40) {
            return Err("decals: the mark does not go around the corner and over the sill");
        }
    }
    for off in [above, beside] {
        if (off.r as i32 - off.g as i32).abs() > 24 || off.g < 40 {
            return Err("decals: the wall beside the mark is not the wall's");
        }
    }
    Ok(true)
}

/// A house with an interior (issue #377, ADR 0133): the street is the
/// exterior cell, the house one turned cell whose group is
/// `selftest_level`, its front door shut. From far off nothing of the room
/// is drawn or loaded; near the shut door it loads and still does not draw;
/// the door opens once it is there and the room draws; shut again it does
/// not.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn door(host: &mut dyn GroupHost) -> Result<(), &'static str> {
    use trino_core::{CellGroups, Door, DoorEvent};
    const DT: f32 = 1.0 / 30.0;
    host.parts().1.unload_group(LEVEL);
    host.pump();
    load_until_ready(host, DOOR_GROUP)?;
    // A `BakedScene` borrows `'static` bytes: keep a copy (a few KB, once,
    // in the last step) and give the group back.
    let bytes: &'static [u8] = match host.parts().1.group_blob(DOOR_SCENE) {
        Some(blob) => alloc::boxed::Box::leak(alloc::boxed::Box::from(blob)),
        None => return Err("door: scene blob missing"),
    };
    host.parts().1.unload_group(DOOR_GROUP);
    let baked = BakedScene::parse(bytes).map_err(|_| "door: scene does not parse")?;
    // (The capacities and the `EntityStore` draw below are the ones other
    // steps use: the base N64 has no room for a second copy of the code.)
    let mut cells: Cells<4> = Cells::from_nodes(baked.nodes());
    if (cells.cell_count(), cells.portal_count()) != (2, 1) || cells.exterior() != Some(0) {
        return Err("door: expected the street, one room and one door");
    }
    let def = baked.doors().next().ok_or("door: no door in the blob")?;
    cells.set_preload(def.portal, def.preload);
    let mut groups = CellGroups::<4>::new(0);
    groups.add(1, LEVEL);
    let mut door = Door::new(def.portal, false, def.limit);
    let caps = *host.parts().0.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let camera = |eye: Vec3| Camera3 {
        eye,
        target: Vec3::new(0.0, 1.4, -2.0),
        fov_y: 1.05,
        ..Camera3::DEFAULT
    };
    let mut world: EntityStore<32> = EntityStore::new();
    if world.spawn_iter(baked.nodes()) != baked.nodes().count() {
        return Err("door: the scene has more nodes than the step holds");
    }
    // Models drawn from `eye` under the mask `visible`.
    let draws = |host: &mut dyn GroupHost, eye: Vec3, visible: u64| {
        let renderer = host.parts().0;
        renderer.begin_frame(Color::BLACK);
        renderer.set_camera(&camera(eye));
        renderer.set_light(&DEFAULT_LIGHT);
        world.draw_in(renderer, &trino_core::Mat34::IDENTITY, 0.0, eye, visible);
        renderer.end_frame();
        renderer.stats().models
    };
    let far = Vec3::new(0.0, 1.6, 9.0);
    let near = Vec3::new(2.3, 1.6, 2.5);
    for (eye, loads) in [(far, false), (near, true)] {
        door.update(DT, &mut cells, &groups, host.parts().1);
        let visible = cells.visible(&camera(eye), screen);
        if visible != 0b01 {
            return Err("door: a shut door shows the room");
        }
        let shut = draws(host, eye, visible);
        if shut >= draws(host, eye, u64::MAX) {
            return Err("door: the room of a shut door is drawn");
        }
        groups.stream_at(host.parts().1, &cells, visible, eye);
        let unloaded = host.parts().1.group_state(LEVEL) == trino_core::LoadState::Unloaded;
        if unloaded == loads {
            return Err("door: the room loads with the door far, or not when near");
        }
    }
    load_until_ready(host, LEVEL)?;
    door.ask(true);
    let mut opened = false;
    for _ in 0..60 {
        let event = door.update(DT, &mut cells, &groups, host.parts().1);
        let visible = cells.visible(&camera(near), screen);
        groups.stream_at(host.parts().1, &cells, visible, near);
        loading_frame(host, 100);
        if event == DoorEvent::Opened {
            opened = true;
            break;
        }
    }
    let visible = cells.visible(&camera(near), screen);
    if !opened || door.covered() || visible != 0b11 {
        return Err("door: the open door does not show the room");
    }
    let open = draws(host, near, visible);
    let shut = draws(host, near, 0b01);
    if open <= shut {
        return Err("door: the room of an open door is not drawn");
    }
    door.ask(false);
    for _ in 0..60 {
        if door.update(DT, &mut cells, &groups, host.parts().1) == DoorEvent::Closed {
            break;
        }
    }
    let visible = cells.visible(&camera(near), screen);
    if visible != 0b01 || draws(host, near, visible) != shut {
        return Err("door: shut again, the room still draws");
    }
    let mut line = TextBuf::<96>::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!("TRINO_STEP:door ok draws_shut={shut} draws_open={open}\n"),
    );
    host.parts().1.log(line.as_str());
    groups.release(host.parts().1);
    // The step's own `load_group` holds the room too.
    host.parts().1.unload_group(LEVEL);
    host.pump();
    Ok(())
}

/// The `asset groups` step's log line.
pub fn log_groups(platform: &mut dyn Platform, r: &GroupReport) {
    let mut line = TextBuf::<160>::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "TRINO_STEP:asset groups ok load_frames={} level_bytes={} heap_baseline={} \
             heap_drift={} cycles={} soak_frames={}\n",
            r.load_frames, r.level_bytes, r.heap_baseline, r.heap_drift, r.cycles, r.soak_frames
        ),
    );
    platform.log(line.as_str());
}

/// The stripe pattern `sprites/selftest_quadrants` shows under a
/// color-vision mode (`cvd_icon` in the manifest, and on `ui/selftest`'s
/// first button).
pub const CVD_STRIPES: SpriteId = SpriteId::from_path("sprites/cvd_stripes");

/// Audio that only counts what reaches it: the caption wrapper must pass
/// every call through.
struct CountingAudio {
    sounds: u32,
    music: u32,
}

impl trino_core::Audio for CountingAudio {
    fn play_sound(&mut self, _: trino_core::SoundId) {
        self.sounds += 1;
    }
    fn play_music(&mut self, _: trino_core::MusicId, _: bool) {
        self.music += 1;
    }
    fn stop_music(&mut self) {}
    fn set_master_volume(&mut self, _: f32) {}
}

/// Accessibility (issue #60): the platform keeps the player's settings and
/// the 3-byte save form round-trips; the baked `access/data` holds the
/// semantic colors, the captions and the icons; a slotted card drawn with
/// the deuteranopia palette shows the alternatives (the same draw as the
/// base palette: no shader); the caption queue fills through the audio
/// wrapper and draws a dark box with text over the scene (on the touch
/// screen with `SecondScreen`, where there is one); the UI at 200 % text
/// keeps its texts in their boxes, the high-contrast theme fills the
/// focused button with its yellow and a color-vision mode adds the
/// button's icon; a high-contrast outline rings a card in its color; the
/// flash guard keeps a 10 Hz strobe to 3 flashes a second, reduced motion
/// damps a shake, hold-to-toggle latches. `Ok(false)`
/// after the non-pixel checks where `read_pixel` is unsupported.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn accessibility(
    renderer: &mut dyn Renderer,
    platform: &mut dyn Platform,
) -> Result<bool, &'static str> {
    use trino_core::access::{CaptionMode, MAX_FLASHES_PER_SECOND};
    use trino_core::ui::{NoStrings, Ui, UiEnv, UiScreen};
    use trino_core::{
        AccessBlob, AccessSettings, Audio, CameraFx, CaptionPlace, CaptionStyle, Captions, CvdMode,
        FlashMonitor, HoldToggle, ScreenFlash,
    };

    // 1. Settings: the save form, the platform round trip.
    let want = AccessSettings {
        cvd: CvdMode::Deuteranopia,
        text_scale: 200,
        high_contrast: true,
        captions: CaptionMode::All,
        reduce_motion: true,
        flash_guard: true,
        hold_to_toggle: true,
        cvd_filter: true,
        rumble: 40,
    };
    if AccessSettings::unpack(want.pack()) != Some(want) {
        return Err("accessibility: the packed settings do not round-trip");
    }
    let saved = platform.access();
    platform.set_access(want);
    let kept = platform.access();
    platform.set_access(saved);
    if kept != want || platform.access() != saved {
        return Err("accessibility: the platform does not keep its settings");
    }

    // 2. The baked data.
    let mut blob = AccessBlob::new();
    let data = *blob
        .get(platform)
        .ok_or("accessibility: blob access/data missing or broken")?;
    let rgb = |r, g, b| Color::rgb(r, g, b);
    let (a_base, b_base) = (rgb(220, 40, 40), rgb(40, 160, 60));
    let (a_deut, b_deut) = (rgb(240, 160, 0), rgb(40, 90, 220));
    if data.color("selftest.team_a", CvdMode::Off) != Some(a_base)
        || data.color("selftest.team_b", CvdMode::Deuteranopia) != Some(b_deut)
        || data.color("selftest.team_a", CvdMode::Tritanopia) != Some(a_base)
    {
        return Err("accessibility: a semantic color has the wrong value");
    }
    if data.icon(QUADRANTS) != Some(CVD_STRIPES) {
        return Err("accessibility: the quadrants' color-vision icon is missing");
    }
    let coin = trino_core::SoundId::from_path("sounds/coin");
    let win = trino_core::SoundId::from_path("sounds/win");
    match (data.caption(coin.0), data.caption(win.0)) {
        (Some(c), Some(w)) if c.key == "cap.coin" && !c.important && w.important => {}
        _ => return Err("accessibility: the sounds' captions are wrong"),
    }

    // 3. Motion, flashes, held input (no renderer).
    let mut flash = ScreenFlash::new();
    let guarded = AccessSettings::DEFAULT;
    let open = AccessSettings {
        flash_guard: false,
        ..guarded
    };
    let mut shown = 0;
    for _ in 0..10 {
        shown += flash.trigger(Color::WHITE, 0.05, &guarded) as usize;
        flash.update(0.1);
    }
    if shown != MAX_FLASHES_PER_SECOND || flash.dropped != 7 {
        return Err("accessibility: the flash guard let a 10 Hz strobe through");
    }
    let mut free = ScreenFlash::new();
    let free_shown = (0..10)
        .map(|_| {
            let s = free.trigger(Color::WHITE, 0.05, &open);
            free.update(0.1);
            s as usize
        })
        .sum::<usize>();
    if free_shown != 10 || flash.current().a > trino_core::access::motion::GUARDED_ALPHA {
        return Err("accessibility: flashes without the guard were dropped");
    }
    let mut monitor = FlashMonitor::new();
    let strobe = (0..60).any(|f| monitor.frame(f as f32 / 60.0, ((f / 3) % 2) as f32));
    let mut calm = FlashMonitor::new();
    let slow = (0..120).any(|f| calm.frame(f as f32 / 60.0, ((f / 30) % 2) as f32));
    if !strobe || slow {
        return Err("accessibility: the strobe monitor is wrong");
    }
    let mut fx = CameraFx::new();
    fx.shake(1.0, 1.0);
    fx.kick_fov(0.3, 1.0);
    fx.update(0.05);
    let full = fx.offset(&guarded);
    let damped = fx.offset(&want);
    let (full2, damped2) = (full.dot(full), damped.dot(damped));
    // Squared lengths: the damped shake is at most a fifth of the full one.
    if damped2 > full2 * 0.21 * 0.21 + 1e-8
        || full2 <= 0.0
        || fx.fov_delta(&want) != 0.0
        || fx.fov_delta(&guarded) <= 0.0
    {
        return Err("accessibility: reduced motion does not damp the camera");
    }
    let mut press = InputState::default();
    press.set(trino_core::Button::B, true);
    let idle = InputState::default();
    let (mut hold, mut toggle) = (HoldToggle::new(), HoldToggle::new());
    hold.update(&press, &idle, trino_core::Button::B, &guarded);
    toggle.update(&press, &idle, trino_core::Button::B, &want);
    let held = hold.update(&idle, &press, trino_core::Button::B, &guarded);
    let latched = toggle.update(&idle, &press, trino_core::Button::B, &want);
    if held || !latched {
        return Err("accessibility: hold-to-toggle does not latch");
    }

    // 4. Captions through the audio wrapper.
    let mut captions = Captions::new();
    captions.configure(Some(&data), &want);
    let mut sink = CountingAudio {
        sounds: 0,
        music: 0,
    };
    {
        let mut audio = captions.wrap(&mut sink);
        audio.play_sound(coin);
        audio.play_sound(trino_core::SoundId::from_path("sounds/jump"));
        audio.play_music(trino_core::MusicId::from_path("music/theme"), true);
    }
    if sink.sounds != 2 || sink.music != 1 || captions.len() != 1 {
        return Err("accessibility: the caption wrapper lost a sound or a caption");
    }
    captions.configure(
        Some(&data),
        &AccessSettings {
            captions: CaptionMode::Important,
            ..want
        },
    );
    if captions.on_sound(coin.0, None) || !captions.on_sound(win.0, None) {
        return Err("accessibility: the important mode shows the wrong sounds");
    }

    // 5. The UI at 200 % text, in high contrast, with the icons.
    let bytes = platform
        .blob(UI_SCREEN)
        .ok_or("accessibility: blob ui/selftest missing")?;
    let screen = UiScreen::parse(bytes).map_err(|_| "accessibility: ui/selftest does not parse")?;
    let mut ui: Ui<16> = Ui::new();
    let draw_ui = |r: &mut dyn Renderer, env: &UiEnv<'_>, ui: &mut Ui<16>| {
        for _ in 0..3 {
            r.begin_frame(Color::BLACK);
            ui.draw(r, &screen, env);
            r.end_frame();
        }
        ui.stats()
    };
    let env = UiEnv::of(renderer);
    let plain = draw_ui(renderer, &env, &mut ui);
    let big = draw_ui(
        renderer,
        &env.with_access(&AccessSettings {
            text_scale: 200,
            ..guarded
        }),
        &mut ui,
    );
    if big.overflow != 0 || plain.overflow != 0 {
        return Err("accessibility: a text overflows its button at 200 %");
    }
    let icons = draw_ui(
        renderer,
        &env.with_access(&AccessSettings {
            cvd: CvdMode::Deuteranopia,
            ..guarded
        }),
        &mut ui,
    );
    if icons.draws != plain.draws + 1 {
        return Err("accessibility: the color-vision icon is not drawn");
    }
    let contrast_env = env.with_access(&AccessSettings {
        high_contrast: true,
        ..guarded
    });
    // The first button takes the focus on the first update.
    let _ = ui.update(&screen, &idle, &idle, 0.0);
    draw_ui(renderer, &contrast_env, &mut ui);
    let (_, one) = ui
        .rect_of(&screen, "one")
        .ok_or("accessibility: no `one`")?;
    let probe = (one.pos.x + 4.0, one.pos.y + 3.0);
    let Some(focus) = renderer.read_pixel(probe.0 as u32, probe.1 as u32) else {
        return Ok(false);
    };
    let near = |c: Color, w: Color, t: i32| {
        (c.r as i32 - w.r as i32).abs() <= t
            && (c.g as i32 - w.g as i32).abs() <= t
            && (c.b as i32 - w.b as i32).abs() <= t
    };
    if !near(focus, trino_core::ui::Theme::HIGH_CONTRAST.focus, 40) {
        return Err("accessibility: the high-contrast focus is not its yellow");
    }

    // 6. The palette swap on a slotted card: the same draw, the colors of
    //    the mode.
    let caps = *renderer.caps();
    let size = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -1.5),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let view = camera.view();
    let half = camera.fov_y * 0.5;
    let focal = cos(half) / sin(half) * size.y * 0.5;
    let names = ["selftest.team_a", "", "", "selftest.team_b"];
    for (mode, want_cols) in [
        (CvdMode::Off, [Color::WHITE, a_base, b_base]),
        (CvdMode::Deuteranopia, [Color::WHITE, a_deut, b_deut]),
    ] {
        let params = ModelParams {
            shading: Shading::Unlit,
            palette: Some(data.palette(names, mode)),
            ..ModelParams::DEFAULT
        };
        for _ in 0..3 {
            renderer.begin_frame(Color::BLACK);
            renderer.set_camera(&camera);
            renderer.set_light(&DEFAULT_LIGHT);
            renderer.draw_model(
                SLOTS_CARD,
                &Transform3::default(),
                Material::VertexLit,
                &params,
            );
            renderer.end_frame();
        }
        for (x, w) in [-0.4f32, 0.0, 0.4].into_iter().zip(want_cols) {
            let v = view.transform_point(Vec3::new(x, 0.0, 0.0));
            let px = size.x * 0.5 + v.x * focal / v.z;
            let py = size.y * 0.5 - v.y * focal / v.z;
            let got = renderer
                .read_pixel(px as u32, py as u32)
                .ok_or("accessibility: read-back stopped")?;
            if !near(got, w, 48) {
                return Err(if mode == CvdMode::Off {
                    "accessibility: the base palette shows the wrong colors"
                } else {
                    "accessibility: the deuteranopia palette shows the wrong colors"
                });
            }
        }
    }

    // 7. A high-contrast outline: the white card ringed in yellow (a
    //    second, unlit draw pushed behind it), black there without one.
    let ring = trino_core::Outline::new(trino_core::access::OUTLINE_COLOR, Vec3::ZERO, 0.68)
        .with_pixels(6.0);
    let white = ModelParams {
        shading: Shading::Unlit,
        ..ModelParams::DEFAULT
    };
    let edge = view.transform_point(Vec3::new(0.6, 0.0, 0.0));
    let edge_x = size.x * 0.5 + edge.x * focal / edge.z;
    for with in [true, false] {
        for _ in 0..3 {
            renderer.begin_frame(Color::BLACK);
            renderer.set_camera(&camera);
            renderer.set_light(&DEFAULT_LIGHT);
            trino_core::access::draw_outlined(
                renderer,
                &camera,
                SLOTS_CARD,
                &Transform3::default(),
                Material::VertexLit,
                &white,
                with.then_some(&ring),
            );
            renderer.end_frame();
        }
        let out = renderer
            .read_pixel((edge_x + 2.0) as u32, (size.y * 0.5) as u32)
            .ok_or("accessibility: read-back stopped")?;
        let mid = renderer
            .read_pixel((size.x * 0.5) as u32, (size.y * 0.5) as u32)
            .ok_or("accessibility: read-back stopped")?;
        let want_out = if with {
            trino_core::access::OUTLINE_COLOR
        } else {
            Color::BLACK
        };
        if !near(out, want_out, 48) || !near(mid, Color::WHITE, 48) {
            return Err(if with {
                "accessibility: the outline does not ring the card"
            } else {
                "accessibility: without an outline the card is not alone"
            });
        }
    }

    //    At a gameplay distance (a boar-sized card 15 m away), where the
    //    N64's 16-bit z has about 7 cm a step against the copy's 18 cm gap:
    //    the card stays white, the ring still shows.
    let far = Camera3 {
        eye: camera.eye * 10.0,
        ..camera
    };
    let small = Transform3 {
        scale: Vec3::new(0.9, 0.9, 0.9),
        ..Transform3::default()
    };
    let ring = trino_core::Outline::new(trino_core::access::OUTLINE_COLOR, Vec3::ZERO, 0.6)
        .with_pixels(4.0);
    let far_view = far.view();
    let edge = far_view.transform_point(Vec3::new(0.54, 0.0, 0.0));
    let edge_x = size.x * 0.5 + edge.x * focal / edge.z;
    for _ in 0..3 {
        renderer.begin_frame(Color::BLACK);
        renderer.set_camera(&far);
        renderer.set_light(&DEFAULT_LIGHT);
        trino_core::access::draw_outlined(
            renderer,
            &far,
            SLOTS_CARD,
            &small,
            Material::VertexLit,
            &white,
            Some(&ring),
        );
        renderer.end_frame();
    }
    let out = renderer
        .read_pixel((edge_x + 2.0) as u32, (size.y * 0.5) as u32)
        .ok_or("accessibility: read-back stopped")?;
    let mid = renderer
        .read_pixel((size.x * 0.5) as u32, (size.y * 0.5) as u32)
        .ok_or("accessibility: read-back stopped")?;
    if !near(mid, Color::WHITE, 48) {
        return Err("accessibility: a far outline shows through its object");
    }
    if !near(out, trino_core::access::OUTLINE_COLOR, 48) {
        return Err("accessibility: a far outline does not ring its object");
    }

    // 8. The caption box: dark under the text, the scene around it, a
    //    glyph inside; then on the touch screen where there is one.
    let mut captions = Captions::new();
    captions.configure(Some(&data), &want);
    captions.on_sound(coin.0, None);
    let gray = Color::rgb(200, 200, 200);
    for place in [CaptionPlace::Bottom, CaptionPlace::SecondScreen] {
        let style = CaptionStyle {
            font: FONT,
            place,
            ..CaptionStyle::DEFAULT
        };
        let on = match place {
            CaptionPlace::SecondScreen => match renderer.screen_size(Screen::Bottom) {
                Some(_) => Screen::Bottom,
                None => continue,
            },
            _ => Screen::Top,
        };
        for _ in 0..3 {
            renderer.begin_frame(gray);
            if on == Screen::Bottom && renderer.on_screen(Screen::Bottom) {
                // The touch screen's own background, gray like the top's.
                renderer.fill_rect(Rect::new(0.0, 0.0, 320.0, 240.0), gray);
            }
            captions.draw(renderer, &NoStrings, &style);
            renderer.end_frame();
        }
        let screen_px = renderer
            .screen_size(on)
            .ok_or("accessibility: no caption screen")?;
        let boxes = captions.boxes(
            renderer,
            &NoStrings,
            &style,
            screen_px,
            CaptionPlace::Bottom,
        );
        let r = boxes[0].ok_or("accessibility: no caption box")?;
        let read = |r: &mut dyn Renderer, x: f32, y: f32| {
            r.read_screen_pixel(on, x as u32, y as u32)
                .ok_or("accessibility: read-back stopped")
        };
        // The box's left padding, half-way down (clear of the text and of
        // the high-contrast top and bottom rules).
        let inside = read(renderer, r.pos.x + 1.0, r.pos.y + r.size.y * 0.5)?;
        let outside = read(renderer, r.pos.x + 1.0, r.pos.y - 3.0)?;
        if inside.r > 90 || outside.r < 150 {
            return Err("accessibility: the caption box is not where it should be");
        }
        let px = captions.text_px(screen_px.y);
        let y = r.pos.y + 2.0 * px + 3.0 * px;
        let mut glyph = false;
        let mut x = r.pos.x + 2.0 * px;
        while x < r.pos.x + r.size.x - 2.0 * px && !glyph {
            glyph = read(renderer, x, y)?.r > 150;
            x += 1.0;
        }
        if !glyph {
            return Err("accessibility: the caption box has no text");
        }
    }
    Ok(true)
}

/// Rows of [`UI_COST_SCREEN`]'s list.
pub const UI_COST_ROWS: u16 = 41;

/// A screen of 126 laid-out nodes (a 41-row list of a label and a number
/// in a scroll box, issue #95): what the N64 pays to lay out and draw a
/// menu at the UI budget (`TRINO_UI_COST:` in the ares self-test).
pub static UI_COST_SCREEN: trino_core::ui::UiScreen<'static> = {
    use trino_core::ui::{
        Align, Dir, Justify, NONE, NodeKind, Nodes, Scaling, Size, Theme, UiNode, UiScreen,
    };
    static NODES: [UiNode<'static>; 6] = [
        UiNode {
            kind: NodeKind::Overlay,
            end: 6,
            size: (Size::Fill, Size::Fill),
            ..UiNode::DEFAULT
        },
        UiNode {
            kind: NodeKind::Scroll {
                dir: Dir::Vertical,
                gap: 0,
            },
            parent: 0,
            end: 6,
            size: (Size::Fill, Size::Fill),
            ..UiNode::DEFAULT
        },
        UiNode {
            kind: NodeKind::List {
                dir: Dir::Vertical,
                gap: 1,
                max: 64,
            },
            parent: 1,
            end: 6,
            bind: "rows",
            size: (Size::Fill, Size::Fit),
            ..UiNode::DEFAULT
        },
        UiNode {
            kind: NodeKind::Stack {
                dir: Dir::Horizontal,
                gap: 4,
                align: Align::Center,
                justify: Justify::SpaceBetween,
                wrap: false,
            },
            parent: 2,
            end: 6,
            size: (Size::Fill, Size::Fit),
            ..UiNode::DEFAULT
        },
        UiNode {
            kind: NodeKind::Text,
            parent: 3,
            end: 5,
            text: "{}",
            bind: "name",
            ..UiNode::DEFAULT
        },
        UiNode {
            kind: NodeKind::Text,
            parent: 3,
            end: 6,
            text: "{}",
            bind: "n",
            ..UiNode::DEFAULT
        },
    ];
    UiScreen {
        name: "ui_cost",
        reference: (320, 240),
        scaling: Scaling::Integer,
        wrap: false,
        focus: NONE,
        on_back: "",
        theme: Theme::DEFAULT,
        nodes: Nodes::Slice(&NODES),
    }
};

/// [`UI_COST_SCREEN`]'s values, from the game on demand ([`UiData`]): a
/// new revision lays the screen out again.
///
/// [`UiData`]: trino_core::ui::UiData
pub struct UiCostData {
    pub revision: u32,
}

impl trino_core::ui::UiData for UiCostData {
    fn value(&self, key: &str, item: u16) -> Option<trino_core::ui::UiValue> {
        use trino_core::ui::{UiValue, text_value};
        match key {
            "rows" => Some(UiValue::Int(UI_COST_ROWS as i32)),
            "name" => Some(text_value("PLAYER NAME")),
            "n" => Some(UiValue::Int(item as i32 * 7 + self.revision as i32 % 3)),
            _ => None,
        }
    }

    fn revision(&self) -> Option<u32> {
        Some(self.revision)
    }
}

#[cfg(test)]
mod ui_cost_tests {
    use super::*;

    /// The N64's cost screen sits at the 128-node UI budget and lays out
    /// again on each new revision only.
    #[test]
    fn the_ui_cost_screen_lays_out_126_nodes() {
        use trino_core::ui::{CellMeasure, UiEnv};
        let mut ui = trino_core::Ui::<128>::new();
        let data = UiCostData { revision: 1 };
        let env = UiEnv::of_caps(&trino_core::Caps::N64).with_data(&data);
        ui.layout(&UI_COST_SCREEN, &env, &CellMeasure);
        assert_eq!(ui.stats().nodes, 3 + 3 * UI_COST_ROWS);
        assert!(ui.stats().nodes <= trino_core::Caps::N64.max_ui_nodes);
        assert_eq!(ui.stats().dropped, 0);
    }
}

#[cfg(test)]
mod ui_cost_bench {
    use super::*;
    #[test]
    #[ignore]
    fn bench_layout() {
        use trino_core::ui::{CellMeasure, UiEnv};
        let mut ui = trino_core::Ui::<128>::new();
        let n = 2000;
        let t = std::time::Instant::now();
        for k in 0..n {
            let data = UiCostData { revision: k };
            let env = UiEnv::of_caps(&trino_core::Caps::N64).with_data(&data);
            ui.layout(&UI_COST_SCREEN, &env, &CellMeasure);
        }
        println!(
            "layout {:.1} us",
            t.elapsed().as_secs_f64() * 1e6 / n as f64
        );
    }
}

// ------------------------------------------------------------ math helpers --

/// The `math helpers` step's hash of the quaternion, vector and scalar helpers
/// (issue #183) over a fixed sweep of inputs, **recorded on the PC**: the
/// functions use plain `f32` arithmetic and the core's own bit-defined
/// conversions, so every target must give the same bits (Azahar runs the
/// 3DS's FPU, the browsers WebAssembly's; the N64 only checks the trig, see
/// [`math_helpers`]). The reference
/// values of each function are worked out by hand in
/// `crates/core/tests/math_helpers.rs`; this constant only holds the targets
/// together.
pub const MATH_HASH: u64 = 0x29e4_2491_58c6_295a;
/// The hash of the RON-authored curve (`curves/selftest.curve.ron`, exported to
/// `curves_gen.rs`) read at 2001 times. Unlike [`MATH_HASH`] it was worked
/// out outside the engine: a ten-line Python emulation of `f32` arithmetic
/// that follows the definition of the Hermite segment and the wrap modes.
pub const CURVE_HASH: u64 = 0x78f8_221e_c744_891e;
/// The same for the gradient the step builds, read at 301 times (the bytes of
/// each color), emulated outside the engine too.
pub const GRADIENT_HASH: u64 = 0x6bf3_d22d_fd82_2e1a;
/// The one thing of the step the N64 still computes: the core's trig
/// primitives (`sin_cos`, `atan2`, `sqrt`, whose bits depend on the FPU and
/// from which every other helper is built) folded over a fixed grid through
/// the two smallest public helpers that reach them (`Quat::angle_axis`,
/// `Vec3::signed_angle`) into an FNV-1a (the physics steps' `fnv`),
/// **recorded on the PC**. The N64 leaves the rest out
/// (see [`math_helpers`]).
pub const TRIG_HASH: u32 = 0x682b_3d88;

/// What the `math helpers` step computed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MathHelpersReport {
    pub math: u64,
    pub curve: u64,
    pub gradient: u64,
    /// [`TRIG_HASH`] as computed, on the N64 only (0 where the whole step
    /// runs: the trig is inside `math`).
    pub trig: u32,
}

/// A float from an integer recipe, in `[lo, lo + 0.01 * modulus)`: the same
/// number on every target, with no table and no random generator.
#[inline(never)]
fn recipe(i: u32, mul: u32, add: u32, modulus: u32, lo: f32) -> f32 {
    ((i * mul + add) % modulus) as i32 as f32 * 0.01 + lo
}

/// A running hash of the sweeps' floats that notes, instead of stopping at,
/// a float the targets disagree on (a NaN, a subnormal: the N64 flushes
/// them). One copy of each `put`: the sweeps call them hundreds of times, and
/// the ROM keeps the bytes of every inlined copy.
#[cfg(not(target_os = "none"))]
struct Fold {
    hash: trino_core::StateHasher,
    refused: bool,
}

#[cfg(not(target_os = "none"))]
impl Fold {
    fn new() -> Fold {
        Fold {
            hash: trino_core::StateHasher::new(),
            refused: false,
        }
    }

    #[inline(never)]
    fn f32(&mut self, v: f32) {
        self.refused |= !trino_core::determinism::is_portable(v);
        self.hash.u32(v.to_bits());
    }

    #[cfg(not(target_os = "none"))]
    #[inline(never)]
    fn u32(&mut self, v: u32) {
        self.hash.u32(v);
    }

    #[inline(never)]
    fn vec3(&mut self, v: Vec3) {
        self.f32(v.x);
        self.f32(v.y);
        self.f32(v.z);
    }

    #[inline(never)]
    fn quat(&mut self, q: trino_core::Quat) {
        self.f32(q.x);
        self.f32(q.y);
        self.f32(q.z);
        self.f32(q.w);
    }

    fn finish(self) -> Result<u64, &'static str> {
        if self.refused {
            return Err("math helpers: a helper returned a NaN or a subnormal");
        }
        Ok(self.hash.value())
    }
}

/// The quaternion, vector and scalar helpers over a fixed sweep, hashed.
#[cfg(not(target_os = "none"))]
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn math_sweep() -> Result<u64, &'static str> {
    use trino_core::scalar;
    use trino_core::{EulerOrder, Quat};
    let mut h = Fold::new();
    for i in 0..48u32 {
        let e = Vec3::new(
            recipe(i, 7, 3, 620, -3.1),
            recipe(i, 13, 5, 300, -1.5),
            recipe(i, 29, 11, 620, -3.1),
        );
        let e2 = Vec3::new(
            recipe(i, 17, 1, 620, -3.1),
            recipe(i, 5, 9, 300, -1.5),
            recipe(i, 11, 2, 620, -3.1),
        );
        let v = Vec3::new(
            recipe(i, 3, 1, 19, -0.9) + 0.005,
            recipe(i, 5, 2, 23, -1.1) + 0.005,
            recipe(i, 7, 3, 17, -0.8) + 0.005,
        );
        let w = Vec3::new(
            recipe(i, 11, 4, 13, -0.6) + 0.005,
            recipe(i, 3, 5, 29, -1.3) + 0.005,
            recipe(i, 13, 6, 31, -1.5) + 0.005,
        );
        for order in [EulerOrder::Zxy, EulerOrder::Xyz, EulerOrder::Zyx] {
            let q = Quat::from_euler(order, e);
            h.quat(q);
            h.vec3(q.to_euler(order));
        }
        let q = Quat::from_euler(EulerOrder::Zxy, e);
        let q2 = Quat::from_euler(EulerOrder::Zxy, e2);
        h.vec3(q.rotate(v));
        h.quat(q.inverse());
        h.f32(q.angle(q2));
        h.quat(q.slerp(q2, 0.35));
        h.quat(q.slerp_unclamped(q2, 1.6));
        h.quat(Quat::angle_axis(e.x, v));
        h.quat(Quat::from_to(v, w));
        h.quat(Quat::look_rotation(v, w));
        h.vec3(v.project_on_plane(w));
        h.f32(v.signed_angle(w, e));
        h.vec3(v.clamp_magnitude(0.9));
        let (a, b) = (e.x, e2.z);
        h.f32(scalar::lerp(a, b, 0.3));
        h.f32(scalar::lerp_unclamped(a, b, 1.7));
        h.f32(scalar::inverse_lerp(a, b, e.y));
        h.f32(scalar::move_towards(a, b, 0.7));
        h.f32(scalar::delta_angle(a, b));
        h.f32(scalar::move_towards_angle(a, b, 0.4));
        let mut vel = 0.0;
        let mut x = a;
        for _ in 0..8 {
            x = scalar::smooth_damp(x, b, &mut vel, 0.3, 4.0, 1.0 / 30.0);
            h.f32(x);
        }
        h.f32(vel);
    }
    h.finish()
}

/// The generated curve read at 2001 times, from before its first key to 1.5
/// laps past its last (it plays back and forth after).
#[cfg(not(target_os = "none"))]
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn curve_sweep() -> Result<u64, &'static str> {
    let curve = SPARK_LOOK
        .size
        .ok_or("math helpers: the look has no size curve")?;
    curve
        .validate()
        .map_err(|_| "math helpers: the generated curve is invalid")?;
    let mut h = Fold::new();
    for i in 0..2001u32 {
        let t = i as i32 as f32 * 0.001_25 - 0.5;
        h.f32(curve.evaluate(t));
    }
    h.finish()
}

// snippet: cookbook-curve-look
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
// snippet: end

/// The gradient the step builds (the look's colors, blended and stepped), read
/// at 301 times.
#[cfg(not(target_os = "none"))]
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn gradient_sweep() -> u64 {
    let mut h = trino_core::StateHasher::new();
    for mode in [GradientMode::Blend, GradientMode::Fixed] {
        let g = Gradient::new(&SPARK_COLORS, &SPARK_ALPHAS, mode);
        for i in 0..301u32 {
            let c = g.evaluate(i as i32 as f32 * 0.004 - 0.1);
            // The four bytes in order: what `bytes(&[r, g, b, a])` hashes, through the
            // `u32` the other steps use (the ROM keeps one copy of each).
            h.u32(u32::from_le_bytes([c.r, c.g, c.b, c.a]));
        }
    }
    h.value()
}

/// The core's trig primitives over a fixed grid, hashed: 64 angles up to
/// about 15 radians (so the reduction is exercised) and 64 pairs of vectors.
/// Small on purpose (the N64 runs it): the physics steps' `fnv`, no hasher.
#[cfg(any(test, target_os = "none"))]
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn trig_sweep() -> Result<u32, &'static str> {
    use trino_core::Quat;
    let mut h = 0x811c_9dc5u32;
    let mut portable = true;
    let mut put = |v: f32| {
        portable &= trino_core::determinism::is_portable(v);
        fnv(&mut h, &[v.to_bits()]);
    };
    for i in 0..64u32 {
        let angle = recipe(i, 37, 5, 3000, -15.0);
        let a = Vec3::new(
            recipe(i, 3, 1, 19, -0.9) + 0.005,
            recipe(i, 5, 2, 23, -1.1) + 0.005,
            recipe(i, 7, 3, 17, -0.8) + 0.005,
        );
        let b = Vec3::new(a.z + 0.2, -a.x, a.y * 0.5 + 0.1);
        // sin and cos of half the angle, and the square root that makes the axis unit.
        let q = Quat::angle_axis(angle, a);
        // The square root of |a x b|^2 and the arctangent.
        for v in [q.x, q.y, q.z, q.w, a.signed_angle(b, a)] {
            put(v);
        }
    }
    if portable {
        Ok(h)
    } else {
        Err("math helpers: a trig primitive returned a NaN or a subnormal")
    }
}

/// The `math helpers` step (issue #183): the rotation, vector, scalar, curve
/// and gradient helpers give the PC's bits on every target.
///
/// **On the N64 only the trig primitives are checked** ([`TRIG_HASH`]); the
/// quaternion, vector, scalar, curve and gradient sweeps are left out, as the
/// physics casts are (GitHub #110): their code does not fit the base console's
/// heap next to everything else the self-test links. Everything they compute
/// is built from the trig and from plain `f32` operations, and the PC, the
/// Web and Azahar run all of it.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn math_helpers() -> Result<MathHelpersReport, &'static str> {
    #[cfg(not(target_os = "none"))]
    let r = MathHelpersReport {
        math: math_sweep()?,
        curve: curve_sweep()?,
        gradient: gradient_sweep(),
        trig: 0,
    };
    #[cfg(target_os = "none")]
    let r = {
        // Named, so the look the sweeps read stays a used item; no code.
        let _ = SPARK_LOOK;
        MathHelpersReport {
            math: MATH_HASH,
            curve: CURVE_HASH,
            gradient: GRADIENT_HASH,
            trig: trig_sweep()?,
        }
    };
    if r.curve != CURVE_HASH {
        return Err("math helpers: the RON-authored curve differs from the reference (CURVE_HASH)");
    }
    if r.gradient != GRADIENT_HASH {
        return Err("math helpers: the gradient differs from the reference (GRADIENT_HASH)");
    }
    if r.math != MATH_HASH {
        return Err("math helpers: the math helpers differ from the PC's (MATH_HASH)");
    }
    #[cfg(target_os = "none")]
    if r.trig != TRIG_HASH {
        return Err("math helpers: the trig primitives differ from the PC's (TRIG_HASH)");
    }
    Ok(r)
}

/// `TRINO_STEP:math helpers math=… curve=… gradient=…` (on the N64: one line
/// naming what was left out).
pub fn log_math_helpers(platform: &dyn Platform, r: &MathHelpersReport) {
    #[cfg(target_os = "none")]
    {
        let _ = r;
        platform.log(
            "TRINO_STEP:math helpers: quaternion, vector, scalar, curve and gradient checks \
             left out on the N64 (trig kept)\n",
        );
    }
    #[cfg(not(target_os = "none"))]
    {
        // 192 like the physics step's line: one `TextBuf` size in the ROM.
        let mut line = TextBuf::<192>::new();
        let _ = core::fmt::Write::write_fmt(
            &mut line,
            format_args!(
                "TRINO_STEP:math helpers math={:#018x} curve={:#018x} gradient={:#018x}\n",
                r.math, r.curve, r.gradient
            ),
        );
        platform.log(line.as_str());
    }
}

#[cfg(test)]
mod math_helpers_tests {
    use super::*;

    /// No GPU needed: the same function the step runs on every target. A
    /// failure prints the hashes it found, which is how the pins are set.
    #[test]
    fn the_math_helpers_step_reproduces_its_pinned_values() {
        let found = (
            math_sweep(),
            curve_sweep(),
            Ok::<u64, &str>(gradient_sweep()),
        );
        println!(
            "math={:?} curve={:?} gradient={:?}",
            found.0, found.1, found.2
        );
        let r = math_helpers().unwrap_or_else(|e| panic!("{e}; found {found:#x?}"));
        assert_eq!(
            (r.math, r.curve, r.gradient),
            (MATH_HASH, CURVE_HASH, GRADIENT_HASH)
        );
    }

    /// What the N64 computes on its own: the trig primitives' hash.
    #[test]
    fn the_trig_fold_the_n64_keeps_reproduces_its_pinned_value() {
        let found = trig_sweep();
        println!("trig={found:?}");
        assert_eq!(found, Ok(TRIG_HASH), "found {found:#x?}");
    }
}

// ---------------------------------------------------------------- physics --

/// The `physics` step's course hashes on the PC (issue #66): every target
/// must reproduce them bit for bit — the f32 controller (no FMA, the core's
/// own sqrt) and the fixed-point one.
pub const PHYSICS_HASH: u32 = 0xba58_1be1;
pub const PHYSICS_FX_HASH: u32 = 0xffa3_22c7;
/// Physics 2.2 (issue #181): the same venue with every solid but the floor
/// turned about Y, its rays, overlaps and a turned trigger zone (pinned from
/// the PC run; see `docs/adr/0035-physics-2.md` §23 for where else it ran).
pub const PHYSICS_YAW_HASH: u32 = 0x3c33_356c;
/// Solids in the step's venue (the issue's 500-solid scene).
///
/// The N64 stack budget (main stack 64 KB, `check_stack` fails the self-test
/// above 60 KB): the venue (`500 * 44 B` = 22 000 B, `Solid` is 44 bytes since
/// the turn, 28 before), the grid's `starts` (800 B) and `refs` (4 096 B) live
/// on the frame of `physics_venue` alone, which no other block of the step
/// shares (the hub's game and buffers are on `physics_hub`'s frame, the
/// triggers and the mesh on `physics`'s own, a few hundred bytes). The first
/// turned version kept all of it on one frame and the CI's ares run measured
/// 65 280 B at the peak (main: 55 808 B). Frames of the PC build (the
/// stack-usage report, `-Zemit-stack-sizes`, a proxy for the console's): `physics`
/// 38 808 B before the split; after it `physics_venue` 27 576 B, `physics_hub`
/// 11 112 B and `physics` 776 B, one at a time. Do not box the array: boxing a
/// value that big still builds it on the stack first.
pub const VENUE_SOLIDS: usize = 500;
/// The venue grid's cell size (m).
pub const VENUE_CELL: f32 = 24.0;
/// Rays and controller steps the venue times, scanned and gridded.
pub const VENUE_RAYS: usize = 64;
pub const VENUE_STEPS: usize = 16;

/// What the `physics` step measured.
#[derive(Clone, Copy, Debug, Default)]
pub struct PhysicsProbe {
    pub hash: u32,
    pub fx_hash: u32,
    /// The venue: [`VENUE_RAYS`] rays, then [`VENUE_STEPS`] controller
    /// steps, through a linear scan and through the grid (µs).
    pub rays_scan_us: u32,
    pub rays_grid_us: u32,
    pub steps_scan_us: u32,
    pub steps_grid_us: u32,
    /// castle64's hub frame (its camera ray and player step), the same.
    pub hub_scan_us: u32,
    pub hub_grid_us: u32,
    pub hub_solids: u32,
    /// The `collision/rock` mesh's triangles and where a body dropped on
    /// it stood (millimetres; 0 without the blob).
    pub mesh_tris: u32,
    pub mesh_feet_mm: i32,
    /// The turned venue (issue #181): the hash of its rays, overlaps and
    /// trigger events, how many rays hit a turned solid, and the cost of
    /// [`VENUE_RAYS`] rays scanned and gridded and of as many overlaps (µs).
    pub yaw_hash: u32,
    pub yaw_hits: u32,
    pub yaw_rays_scan_us: u32,
    pub yaw_rays_grid_us: u32,
    pub yaw_overlaps_us: u32,
}

fn fnv(h: &mut u32, words: &[u32]) {
    for w in words {
        for b in w.to_le_bytes() {
            *h = (*h ^ b as u32).wrapping_mul(0x0100_0193);
        }
    }
}

/// The course every target drives (no allocation): a 30° ramp to a deck,
/// a 0.25 m ledge climbed as a step, a one-way deck jumped up through, a
/// 50° ramp slid off, and a lift carrying the body. Returns the hash of
/// every position and which of those it did (bits: ramp, step, one-way,
/// slide, lift).
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn physics_course<S: trino_core::physics::Scalar>() -> (u32, u8) {
    use trino_core::physics::{Box3, CharacterController, ControllerConfig, RampDir, Surface, V3};
    let v = |x: f32, y: f32, z: f32| V3::new(S::from_f32(x), S::from_f32(y), S::from_f32(z));
    let b = |a: V3<S>, c: V3<S>| Box3::new(a, c);
    let fixed = [
        Surface::solid(b(v(-20.0, -1.0, -20.0), v(20.0, 0.0, 20.0))),
        Surface::ramp(b(v(2.0, 0.0, -2.0), v(6.0, 1.5, 2.0)), RampDir::PosX),
        Surface::solid(b(v(6.0, 0.0, -2.0), v(10.0, 1.5, 2.0))),
        Surface::solid(b(v(10.0, 1.5, -2.0), v(12.0, 1.75, 2.0))),
        Surface::one_way(b(v(12.0, 3.0, -2.0), v(16.0, 3.2, 2.0))),
        Surface::ramp(b(v(-6.0, 0.0, 4.0), v(-3.0, 3.6, 8.0)), RampDir::NegX),
    ];
    let cfg = ControllerConfig {
        step_height: S::from_f32(0.3),
        snap_down: S::from_f32(0.1),
        ..ControllerConfig::new(v(0.3, 0.55, 0.3), S::from_int(25), S::from_int(20))
            .with_max_slope_deg(45.0)
    };
    let dt = S::from_f32(1.0 / 60.0);
    let lift = |f: i32| {
        // A lift at x -10, rising 0.01 per frame for 100 frames.
        let y = S::from_f32(0.5) + S::from_int(f.min(100)) * S::from_f32(0.01);
        let up = V3::new(S::ZERO, y, S::ZERO);
        b(v(-11.0, 0.0, -1.0) + up, v(-9.0, 0.2, 1.0) + up)
    };
    let mut world = [Surface::solid(b(V3::ZERO, V3::ZERO)); 7];
    world[..6].copy_from_slice(&fixed);
    let mut h = 0x811c_9dc5u32;
    let mut did = 0u8;
    // Five short runs: (start, walk velocity x z, jump frame).
    type Run = ((f32, f32, f32), (f32, f32), i32);
    let runs: [Run; 5] = [
        ((0.0, 0.56, 0.0), (3.0, 0.0), -1),
        ((8.0, 2.06, 0.0), (3.0, 0.0), -1),
        ((11.0, 2.31, 0.0), (2.0, 0.0), 5),
        ((-4.5, 6.0, 6.0), (0.0, 0.0), -1),
        ((-10.0, 1.26, 0.0), (0.0, 0.0), -1),
    ];
    for (k, (at, (vx, vz), jump)) in runs.into_iter().enumerate() {
        let mut c = CharacterController::new(cfg, v(at.0, at.1, at.2));
        for f in 0..120i32 {
            c.vel.x = S::from_f32(vx);
            c.vel.z = S::from_f32(vz);
            c.jump(f == jump, S::from_int(9));
            world[6] = Surface::solid(lift(f));
            if c.standing_on == Some(6) && (1..=100).contains(&f) {
                c.carry(V3::new(S::ZERO, S::from_f32(0.01), S::ZERO));
            }
            let rep = c.step(dt, &world, &[]);
            did |= (rep.standing_on == Some(1) && rep.on_ground) as u8
                | (rep.stepped as u8) << 1
                | ((rep.standing_on == Some(4)) as u8) << 2
                | (rep.sliding as u8) << 3
                | ((rep.standing_on == Some(6) && f > 50) as u8) << 4;
            let p = c.pos;
            let bits = |x: S| (x.to_f32()).to_bits();
            fnv(
                &mut h,
                &[
                    k as u32,
                    bits(p.x),
                    bits(p.y),
                    bits(p.z),
                    rep.on_ground as u32 | (rep.sliding as u32) << 1 | (rep.stepped as u32) << 2,
                ],
            );
        }
    }
    (h, did)
}

/// A deterministic 500-solid venue (400 × 400 m) on four layers.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn venue(out: &mut [trino_core::physics::Solid; VENUE_SOLIDS]) {
    use trino_core::Aabb;
    let mut r = 0x1234_5678u32;
    let mut next = || {
        r ^= r << 13;
        r ^= r >> 17;
        r ^= r << 5;
        (r >> 8) as f32 / (1u32 << 24) as f32
    };
    for (i, s) in out.iter_mut().enumerate() {
        let c = Vec3::new(next() * 400.0 - 200.0, next() * 8.0, next() * 400.0 - 200.0);
        let h = Vec3::new(0.5 + next() * 5.5, 0.5 + next() * 3.5, 0.5 + next() * 5.5);
        *s = trino_core::physics::Solid::new(Aabb::from_center_half(c, h), 1 << (i % 4));
    }
    // A floor under it all, last (so it is not the first hit of a scan).
    out[VENUE_SOLIDS - 1] = trino_core::physics::Solid::new(
        Aabb::new(
            Vec3::new(-210.0, -1.0, -210.0),
            Vec3::new(210.0, 0.0, 210.0),
        ),
        1,
    );
}

/// Ray `i` of the venue's timing and checks.
fn venue_ray(i: usize) -> (Vec3, Vec3) {
    let a = i as f32 * 0.37;
    let o = Vec3::new(sin(a) * 180.0, 2.0 + (i % 5) as f32, cos(a * 1.3) * 180.0);
    let d = Vec3::new(cos(a * 2.1), -0.05, sin(a * 1.7)).normalized();
    (o, d)
}

/// The venue with every solid but the floor turned about Y by
/// `(i % 11 + 1) × 7.5°`, in place (the N64's stack holds one array).
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn venue_yawed(solids: &mut [trino_core::physics::Solid; VENUE_SOLIDS]) {
    for (i, s) in solids.iter_mut().enumerate().take(VENUE_SOLIDS - 1) {
        let turn = (i % 11 + 1) as f32 * 7.5 * (core::f32::consts::PI / 180.0);
        *s = trino_core::physics::Solid::yawed(s.aabb.center(), s.aabb.half(), turn, s.layer);
    }
}

/// The turned venue (issue #181): the grid answers what a scan answers for
/// rays and overlaps over solids turned off the axes (their bounds are what
/// the grid cells see), and a 45° zone fires its trigger by its footprint,
/// not its bounds. Hashes what it computed and times the queries.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn physics_yaw(
    platform: &mut dyn Platform,
    solids: &mut [trino_core::physics::Solid; VENUE_SOLIDS],
    starts: &mut [u16],
    refs: &mut [u16],
    p: &mut PhysicsProbe,
) -> Result<(), &'static str> {
    use trino_core::Aabb;
    use trino_core::physics::{
        self, LAYER_ALL, Solid, StaticWorld, TriggerEvent, TriggerPhase, TriggerTracker,
    };
    venue_yawed(solids);
    let solids: &[Solid] = solids;
    let need = StaticWorld::size(solids, VENUE_CELL).ok_or("physics: turned venue grid size")?;
    if need.starts > starts.len() || need.refs > refs.len() {
        return Err("physics: turned venue grid buffers too small");
    }
    let grid = StaticWorld::build(solids, VENUE_CELL, starts, refs)
        .ok_or("physics: turned venue grid did not build")?;
    let mut h = 0x811c_9dc5u32;
    for i in 0..VENUE_RAYS {
        let (o, d) = venue_ray(i);
        let mask = [LAYER_ALL, 1, 6][i % 3];
        let hit = grid.raycast(o, d, 120.0, mask);
        if hit != physics::raycast_solids(o, d, 120.0, mask, solids) {
            return Err("physics: a turned grid ray differs from the scan");
        }
        if let Some(hit) = hit {
            if solids[hit.index].is_yawed() {
                p.yaw_hits += 1;
            }
            fnv(
                &mut h,
                &[
                    i as u32,
                    hit.t.to_bits(),
                    hit.index as u32,
                    hit.normal.x.to_bits(),
                    hit.normal.y.to_bits(),
                    hit.normal.z.to_bits(),
                ],
            );
        }
        let q = Aabb::from_center_half(o, Vec3::new(8.0, 3.0, 8.0));
        let (mut a, mut b) = ([0u16; 16], [0u16; 16]);
        let (na, nb) = (
            grid.overlap_aabb(&q, mask, &mut a),
            physics::overlap_solids(&q, mask, solids, &mut b),
        );
        if na != nb || a[..na.min(16)] != b[..nb.min(16)] {
            return Err("physics: a turned grid overlap differs from the scan");
        }
        fnv(&mut h, &[na as u32]);
        for id in &a[..na.min(16)] {
            fnv(&mut h, &[*id as u32]);
        }
    }
    if p.yaw_hits < 16 {
        return Err("physics: fewer than 16 rays hit a turned solid");
    }
    // A thin zone turned 45°: its footprint runs along (1, -1) through
    // (1, 1). On its axis, the body is inside; in the bounds' empty corner
    // it is not.
    let zones = [Solid::yawed(
        Vec3::new(1.0, 1.0, 1.0),
        Vec3::new(1.0, 1.0, 0.25),
        45.0 * (core::f32::consts::PI / 180.0),
        1,
    )];
    let mut tracker = TriggerTracker::<4>::new();
    let mut ev = [TriggerEvent {
        body: 0,
        trigger: 0,
        phase: TriggerPhase::Stay,
    }; 4];
    let mut phases = [TriggerPhase::Stay; 3];
    for (k, at) in [(1.0f32, 1.0f32), (1.5, 0.5), (1.5, 1.5)]
        .iter()
        .enumerate()
    {
        tracker.begin_frame();
        tracker.track(
            7,
            &Aabb::from_center_half(Vec3::new(at.0, 1.0, at.1), Vec3::new(0.1, 0.1, 0.1)),
            &zones,
            LAYER_ALL,
        );
        if tracker.end_frame(&mut ev) != 1 {
            return Err("physics: a turned trigger frame reported no event");
        }
        phases[k] = ev[0].phase;
        fnv(
            &mut h,
            &[ev[0].body as u32, ev[0].trigger as u32, ev[0].phase as u32],
        );
    }
    if phases != [TriggerPhase::Enter, TriggerPhase::Stay, TriggerPhase::Exit] {
        return Err("physics: a turned trigger did not follow its footprint");
    }
    p.yaw_hash = h;
    // Say what this target computed before judging it.
    let mut line = TextBuf::<96>::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!("TRINO_STEP:physics yaw hash={h:08x} hits={}\n", p.yaw_hits),
    );
    platform.log(line.as_str());

    // The cost: rays scanned and gridded, overlaps gridded.
    let clock = |pl: &dyn Platform| pl.now_micros() as u32;
    let mut sink = 0.0f32;
    let t0 = clock(platform);
    for i in 0..VENUE_RAYS {
        let (o, d) = venue_ray(i);
        sink += physics::raycast_solids(o, d, 120.0, LAYER_ALL, solids).map_or(0.0, |h| h.t);
    }
    let t1 = clock(platform);
    for i in 0..VENUE_RAYS {
        let (o, d) = venue_ray(i);
        sink += grid.raycast(o, d, 120.0, LAYER_ALL).map_or(0.0, |h| h.t);
    }
    let t2 = clock(platform);
    let mut ids = [0u16; 16];
    for i in 0..VENUE_RAYS {
        let (o, _) = venue_ray(i);
        let q = Aabb::from_center_half(o, Vec3::new(8.0, 3.0, 8.0));
        sink += grid.overlap_aabb(&q, LAYER_ALL, &mut ids) as f32;
    }
    let t3 = clock(platform);
    p.yaw_rays_scan_us = t1.wrapping_sub(t0);
    p.yaw_rays_grid_us = t2.wrapping_sub(t1);
    p.yaw_overlaps_us = t3.wrapping_sub(t2);
    if !sink.is_finite() {
        return Err("physics: the timed turned queries went wrong");
    }
    Ok(())
}

/// The venue half of the `physics` step: the 500-solid venue on its own
/// frame (grid == scan, the cost of rays and controller steps), then the
/// same venue turned about Y. Out of line so the 22 KB array does not share
/// a frame with the hub's game, the buffers and the mesh of the rest of the
/// step: the N64's stack is 64 KB and `check_stack` fails above 60 KB.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn physics_venue(platform: &mut dyn Platform, p: &mut PhysicsProbe) -> Result<(), &'static str> {
    use trino_core::Aabb;
    use trino_core::physics::{
        self, CharacterController, LAYER_ALL, Solid, StaticWorld, V3, World,
    };
    // The venue: grid == scan, then the cost of each.
    let mut solids = [Solid::new(Aabb::EMPTY, 0); VENUE_SOLIDS];
    venue(&mut solids);
    const CELL: f32 = VENUE_CELL;
    let mut starts = [0u16; 20 * 20];
    let mut refs = [0u16; 2048];
    let need = StaticWorld::size(&solids, CELL).ok_or("physics: venue grid size")?;
    if need.starts > starts.len() || need.refs > refs.len() {
        return Err("physics: venue grid buffers too small");
    }
    let grid = StaticWorld::build(&solids, CELL, &mut starts, &mut refs)
        .ok_or("physics: venue grid did not build")?;
    let ray = venue_ray;
    for i in 0..VENUE_RAYS {
        let (o, d) = ray(i);
        let mask = [LAYER_ALL, 1, 6][i % 3];
        if grid.raycast(o, d, 120.0, mask) != physics::raycast_solids(o, d, 120.0, mask, &solids) {
            return Err("physics: a grid ray differs from the scan");
        }
        let q = Aabb::from_center_half(o, Vec3::new(8.0, 3.0, 8.0));
        let (mut a, mut b) = ([0u16; 16], [0u16; 16]);
        let (na, nb) = (
            grid.overlap_aabb(&q, mask, &mut a),
            physics::overlap_solids(&q, mask, &solids, &mut b),
        );
        if na != nb || a[..na.min(16)] != b[..nb.min(16)] {
            return Err("physics: a grid overlap differs from the scan");
        }
    }
    let clock = |pl: &dyn Platform| pl.now_micros() as u32;
    let t0 = clock(platform);
    let mut sink = 0.0f32;
    for i in 0..VENUE_RAYS {
        let (o, d) = ray(i);
        sink += physics::raycast_solids(o, d, 120.0, LAYER_ALL, &solids).map_or(0.0, |h| h.t);
    }
    let t1 = clock(platform);
    for i in 0..VENUE_RAYS {
        let (o, d) = ray(i);
        sink += grid.raycast(o, d, 120.0, LAYER_ALL).map_or(0.0, |h| h.t);
    }
    let t2 = clock(platform);
    p.rays_scan_us = t1.wrapping_sub(t0);
    p.rays_grid_us = t2.wrapping_sub(t1);
    // Controller steps: the venue as a scanned list (dynamics) or gridded.
    let body = physics::ControllerConfig::new(V3::new(0.3, 0.55, 0.3), 25.0, 20.0);
    let walk = |world: &World, pl: &dyn Platform| {
        let mut c = CharacterController::new(body, V3::new(3.0, 0.56, 3.0));
        let t = clock(pl);
        for k in 0..VENUE_STEPS {
            c.vel.x = 4.0;
            c.vel.z = if k % 2 == 0 { 2.0 } else { -2.0 };
            c.step_world(1.0 / 60.0, world, &[]);
        }
        (clock(pl).wrapping_sub(t), c.pos)
    };
    let empty: [Solid; 1] = [Solid::new(
        Aabb::new(Vec3::new(1e4, 1e4, 1e4), Vec3::new(1e4, 1e4, 1e4)),
        0,
    )];
    let (mut es, mut er) = ([0u16; 4], [0u16; 4]);
    let none = StaticWorld::build(&empty, 64.0, &mut es, &mut er).ok_or("physics: empty grid")?;
    let (scan_us, scan_pos) = walk(
        &World {
            statics: none,
            dynamics: &solids,
        },
        platform,
    );
    let (grid_us, grid_pos) = walk(
        &World {
            statics: grid,
            dynamics: &[],
        },
        platform,
    );
    if scan_pos != grid_pos {
        return Err("physics: the controller moved differently on the grid");
    }
    p.steps_scan_us = scan_us;
    p.steps_grid_us = grid_us;

    // The same venue turned about Y (issue #181), in place.
    physics_yaw(platform, &mut solids, &mut starts, &mut refs, p)?;
    if p.yaw_hash != PHYSICS_YAW_HASH {
        return Err("physics: the turned venue differs from the PC (PHYSICS_YAW_HASH)");
    }
    // The N64's budget (ADR 0035 §23): a turned venue within 2x and 3x of
    // the aligned one (layout noise stays under it).
    #[cfg(target_os = "none")]
    if p.yaw_rays_scan_us > 2 * p.rays_scan_us || p.yaw_rays_grid_us > 3 * p.rays_grid_us {
        return Err("physics: turned rays cost more than 2x (scan) or 3x (grid) the aligned ones");
    }
    if !sink.is_finite() {
        return Err("physics: the timed queries went wrong");
    }
    Ok(())
}

/// The hub half of the `physics` step: castle64's own frame (its ray and
/// its player step), scanned and gridded. Out of line, on its own frame (see
/// `physics_venue`).
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn physics_hub(platform: &mut dyn Platform, p: &mut PhysicsProbe) -> Result<(), &'static str> {
    use trino_core::Aabb;
    use trino_core::physics::{
        self, CharacterController, LAYER_ALL, Solid, StaticWorld, V3, World,
    };
    let clock = |pl: &dyn Platform| pl.now_micros() as u32;
    let mut sink = 0.0f32;
    // castle64's hub frame: its ray and its player step, scanned (what the
    // game does) and with its blocks gridded.
    let mut game = crate::Castle64Game::new(Vec2::new(320.0, 240.0));
    game.goto_level(0);
    let mut hub = [Solid::new(Aabb::EMPTY, 0); 64];
    let (n_static, n) = game.frame_solids(&mut hub);
    p.hub_solids = n as u32;
    let (cfg, pos, target, dir, len) = game.frame_queries();
    let mut boxes = [Aabb::EMPTY; 64];
    for (b, s) in boxes.iter_mut().zip(&hub[..n]) {
        *b = s.aabb;
    }
    let (mut hs, mut hr) = ([0u16; 512], [0u16; 1024]);
    let hub_grid = StaticWorld::build(&hub[..n_static], 8.0, &mut hs, &mut hr)
        .ok_or("physics: hub grid buffers too small")?;
    let reps = 32;
    let t0 = clock(platform);
    for _ in 0..reps {
        sink += physics::raycast_distance(target, dir, len, &boxes[..n]);
        let mut c = CharacterController::new(cfg, pos.into());
        let mut surf = [physics::Surface::solid(physics::Box3::new(V3::ZERO, V3::ZERO)); 64];
        for (o, s) in surf.iter_mut().zip(&hub[..n]) {
            *o = s.into();
        }
        c.step(1.0 / 60.0, &surf[..n], &[]);
        sink += c.pos.y;
    }
    let t1 = clock(platform);
    let hub_world = World {
        statics: hub_grid,
        dynamics: &hub[n_static..n],
    };
    for _ in 0..reps {
        sink += hub_world
            .raycast(target, dir, len, LAYER_ALL)
            .map_or(len, |h| h.t);
        let mut c = CharacterController::new(cfg, pos.into());
        c.step_world(1.0 / 60.0, &hub_world, &[]);
        sink += c.pos.y;
    }
    let t2 = clock(platform);
    p.hub_scan_us = t1.wrapping_sub(t0) / reps;
    p.hub_grid_us = t2.wrapping_sub(t1) / reps;
    if !sink.is_finite() {
        return Err("physics: the timed queries went wrong");
    }
    Ok(())
}

/// The physics step (issue #66): the controller course on f32 and on fixed
/// point (hashes pinned to the PC's), the grid answering exactly what a
/// scan answers on a 500-solid venue (rays and overlaps), the cost of
/// rays and controller steps there and of castle64's own hub frame, both
/// ways, triggers, and a body standing on the `collision/rock` mesh.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn physics(platform: &mut dyn Platform) -> Result<PhysicsProbe, &'static str> {
    use trino_core::physics::{
        self, CharacterController, LAYER_ALL, MeshCollider, MeshInstance, Solid, TriggerEvent,
        TriggerPhase, TriggerTracker, V3,
    };
    use trino_core::{Aabb, Mat34};
    let ((hash, did), (fx_hash, fx_did)) =
        (physics_course::<f32>(), physics_course::<physics::Fx>());
    let mut p = PhysicsProbe {
        hash,
        fx_hash,
        ..PhysicsProbe::default()
    };
    for (d, what) in [(did, "f32"), (fx_did, "fixed-point")] {
        let _ = what;
        if d & 1 == 0 {
            return Err("physics: the course never stood on the 30° ramp");
        }
        if d & 2 == 0 {
            return Err("physics: the course never climbed the step");
        }
        if d & 4 == 0 {
            return Err("physics: the course never landed on the one-way deck");
        }
        if d & 8 == 0 {
            return Err("physics: the course never slid on the 50° ramp");
        }
        if d & 16 == 0 {
            return Err("physics: the course never rode the lift");
        }
    }
    // Say what this target computed before judging it (a mismatch names
    // the hashes to compare with the PC's).
    let mut line = TextBuf::<96>::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!("TRINO_STEP:physics course hash={hash:08x} fx={fx_hash:08x}\n"),
    );
    platform.log(line.as_str());
    if p.hash != PHYSICS_HASH {
        return Err("physics: the f32 course moved differently from the PC (PHYSICS_HASH)");
    }
    if p.fx_hash != PHYSICS_FX_HASH {
        return Err("physics: the fixed-point course differs from the PC (PHYSICS_FX_HASH)");
    }

    // The venue, then the same venue turned about Y (issue #181), then the
    // hub's frame: each on its own stack frame.
    physics_venue(platform, &mut p)?;
    physics_hub(platform, &mut p)?;

    // Triggers: enter, stay, exit, in order.
    let zones = [Solid::new(
        Aabb::new(Vec3::new(0.0, 0.0, 0.0), Vec3::new(2.0, 2.0, 2.0)),
        1,
    )];
    let mut tracker = TriggerTracker::<4>::new();
    let mut ev = [TriggerEvent {
        body: 0,
        trigger: 0,
        phase: TriggerPhase::Stay,
    }; 4];
    let mut phases = [TriggerPhase::Stay; 3];
    for (k, x) in [1.0f32, 1.5, 5.0].iter().enumerate() {
        tracker.begin_frame();
        tracker.track(
            7,
            &Aabb::from_center_half(Vec3::new(*x, 1.0, 1.0), Vec3::new(0.2, 0.2, 0.2)),
            &zones,
            LAYER_ALL,
        );
        if tracker.end_frame(&mut ev) != 1 {
            return Err("physics: a trigger frame reported no event");
        }
        phases[k] = ev[0].phase;
    }
    if phases != [TriggerPhase::Enter, TriggerPhase::Stay, TriggerPhase::Exit] {
        return Err("physics: triggers did not enter, stay and exit");
    }

    // The baked mesh collider (`collision/rock`, every target's bake).
    if let Some(blob) = platform.blob(BlobId::from_path("collision/rock")) {
        let mesh =
            MeshCollider::parse(blob).map_err(|_| "physics: collision/rock does not parse")?;
        p.mesh_tris = mesh.triangle_count() as u32;
        let inst = MeshInstance::new(
            mesh,
            Mat34::from_rotation_scale_translation(
                Vec3::ZERO,
                Vec3::new(5.0, 2.2, 5.0),
                Vec3::ZERO,
            ),
        );
        let top = inst
            .raycast(Vec3::new(0.0, 10.0, 0.0), Vec3::new(0.0, -1.0, 0.0), 20.0)
            .ok_or("physics: a ray missed the rock")?;
        let cfg = physics::ControllerConfig::new(V3::new(0.3, 0.55, 0.3), 25.0, 20.0);
        let mut c = CharacterController::new(cfg, V3::new(0.0, 4.0, 0.0));
        for _ in 0..120 {
            c.step(1.0 / 60.0, &[], &[&inst]);
        }
        let feet = c.pos.y - 0.55;
        if !c.on_ground || (feet - (10.0 - top.t)).abs() > 0.05 {
            return Err("physics: a body did not land on the rock's mesh");
        }
        p.mesh_feet_mm = trino_core::math3d::to_i32(feet * 1000.0);
    } else {
        return Err("physics: collision/rock blob missing");
    }
    Ok(p)
}

/// `TRINO_STEP:physics …` and the `TRINO_PHYSICS_COST:` line the hosts'
/// tools read (`cargo xtask test n64` prints it).
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn log_physics(platform: &mut dyn Platform, p: &PhysicsProbe) {
    let mut line = TextBuf::<192>::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "TRINO_STEP:physics hash={:08x} fx={:08x} mesh_tris={} feet_mm={}\n",
            p.hash, p.fx_hash, p.mesh_tris, p.mesh_feet_mm
        ),
    );
    platform.log(line.as_str());
    let mut cost = TextBuf::<192>::new();
    let _ = core::fmt::Write::write_fmt(
        &mut cost,
        format_args!(
            "TRINO_PHYSICS_COST: solids={} rays={} rays_scan_us={} rays_grid_us={} steps={} \
             steps_scan_us={} steps_grid_us={} hub_solids={} hub_scan_us={} hub_grid_us={}\n",
            VENUE_SOLIDS,
            VENUE_RAYS,
            p.rays_scan_us,
            p.rays_grid_us,
            VENUE_STEPS,
            p.steps_scan_us,
            p.steps_grid_us,
            p.hub_solids,
            p.hub_scan_us,
            p.hub_grid_us
        ),
    );
    platform.log(cost.as_str());
    let mut yaw = TextBuf::<160>::new();
    let _ = core::fmt::Write::write_fmt(
        &mut yaw,
        format_args!(
            "TRINO_PHYSICS_YAW_COST: solids={} rays={} rays_scan_us={} rays_grid_us={} \
             overlaps_us={} hits={} size_of_solid={}\n",
            VENUE_SOLIDS,
            VENUE_RAYS,
            p.yaw_rays_scan_us,
            p.yaw_rays_grid_us,
            p.yaw_overlaps_us,
            p.yaw_hits,
            core::mem::size_of::<trino_core::physics::Solid>()
        ),
    );
    platform.log(yaw.as_str());
}

// ---- issue #67: local players and the cross-platform replay ----

/// What the `players` step saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayersReport {
    /// The host's connected mask (the N64 in ares: four ports, `0b1111`).
    pub connected: u8,
    /// Devices the host reported.
    pub devices: u32,
}

/// Local players (issue #67) on this target: the host's own controllers
/// read idle and player 0 is connected where a controller is plugged; then
/// the seat rules on synthetic devices (four ports, a keyboard and pads),
/// so every CPU runs the same fold the PC and the Web use.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn players_checks(input: &mut dyn trino_core::Input) -> Result<PlayersReport, &'static str> {
    use trino_core::{Button, DeviceKind, MAX_PLAYERS, PlayerSetup, Seats};
    let mut last = trino_core::PlayersInput::NONE;
    for _ in 0..3 {
        last = input.poll_players();
        for p in &last.players {
            if p.any_button() || !p.keys.is_empty() || p.triggers != Vec2::ZERO {
                return Err("players: a player reads input with nothing pressed");
            }
        }
        if last.connected >> MAX_PLAYERS != 0 {
            return Err("players: a player past the fourth is connected");
        }
    }
    let press = |b: Button| {
        let mut s = InputState::default();
        s.set(b, true);
        s
    };
    // Four console ports: port k is player k; an empty port reads
    // disconnected.
    let mut seats = Seats::new();
    seats.begin();
    seats.report(DeviceKind::Port, 0, None, press(Button::A));
    seats.report(DeviceKind::Port, 1, None, press(Button::B));
    seats.report(DeviceKind::Port, 3, None, press(Button::Start));
    let p = *seats.finish();
    if p.connected != 0b1011
        || !p.players[0].is_down(Button::A)
        || !p.players[1].is_down(Button::B)
        || p.players[2] != InputState::default()
        || !p.players[3].is_down(Button::Start)
    {
        return Err("players: four ports didn't map to four players");
    }
    // A keyboard and two pads: one player folds them all; two players seat
    // the second pad apart.
    let mut seats = Seats::new();
    let frame = |seats: &mut Seats| {
        seats.begin();
        seats.report(DeviceKind::Keyboard, 0, None, press(Button::A));
        seats.report(DeviceKind::Gamepad, 7, None, press(Button::X));
        seats.report(DeviceKind::Gamepad, 9, None, press(Button::B));
        *seats.finish()
    };
    let one = frame(&mut seats);
    if one.connected != 1
        || !(one.players[0].is_down(Button::A)
            && one.players[0].is_down(Button::X)
            && one.players[0].is_down(Button::B))
    {
        return Err("players: one player didn't fold every device");
    }
    seats.set_setup(PlayerSetup::up_to(2));
    let two = frame(&mut seats);
    if two.connected != 0b11
        || two.players[0].is_down(Button::B)
        || !two.players[1].is_down(Button::B)
    {
        return Err("players: the second pad didn't take player 2");
    }
    Ok(PlayersReport {
        connected: last.connected,
        devices: last.count(),
    })
}

/// `TRINO_STEP:players connected=<mask> players=<n>`.
pub fn log_players(platform: &dyn Platform, r: &PlayersReport) {
    let mut line = TextBuf::<96>::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "TRINO_STEP:players connected={:04b} players={}\n",
            r.connected, r.devices
        ),
    );
    platform.log(line.as_str());
}

/// The recording's group and blob (`[groups.replay]`).
pub const REPLAY_GROUP: trino_core::GroupId = trino_core::GroupId::from_name("replay");
pub const REPLAY_BLOB: BlobId = BlobId::from_path("blobs/replay_castle64");

/// What the `replay` step played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplayReport {
    pub frames: u32,
    /// Hashes compared with the recording's (all of them matched).
    pub checked: u32,
    /// The game's hash after the last frame.
    pub hash: u64,
    pub load_frames: u32,
}

/// Audio that plays nothing (the replay checks the sim, not the sound).
struct Silent;

impl trino_core::Audio for Silent {
    fn play_sound(&mut self, _: trino_core::SoundId) {}
    fn play_music(&mut self, _: trino_core::MusicId, _: bool) {}
    fn stop_music(&mut self) {}
    fn set_master_volume(&mut self, _: f32) {}
}

/// The cross-platform determinism gate (issue #67): castle64's bot run as
/// the PC recorded it (`assets/shared/replays/castle64_green.trec`: wall-
/// clock `dt`s, a state hash every frame), played on this target from a
/// reset game through `update_with`, every hash compared. The recording's
/// group loads first and unloads after. `tamper` flips player 1's A on
/// frame 100: the mutation the step must catch (PC tests).
///
/// With `rerecord`, the target records what it fed the game, with its own
/// hashes, into that sink (the consoles: their debug channel through
/// [`trino_core::replay::LineSink`]): `cargo xtask test` reassembles it and
/// holds it byte for byte to the PC's file — the console's recorder and
/// hashes, end to end.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn replay(
    host: &mut dyn GroupHost,
    game: &mut crate::Castle64Game,
    tamper: bool,
    mut rerecord: Option<&mut dyn trino_core::replay::Sink>,
) -> Result<ReplayReport, &'static str> {
    use trino_core::Game as _;
    use trino_core::replay::{Reader, Recorder};
    let load_frames = load_until_ready(host, REPLAY_GROUP)?;
    game.reset();
    let mut cursor = {
        let platform = host.parts().1;
        let bytes = platform
            .group_blob(REPLAY_BLOB)
            .ok_or("replay: the recording's blob is missing")?;
        let r = Reader::new(bytes).map_err(|e| e.message())?;
        if r.header().game != trino_core::asset_id("castle64") {
            return Err("replay: the recording is another game's");
        }
        if game.state_hash() != Some(r.header().start_hash) {
            return Err("replay: the reset game isn't the recording's start state");
        }
        r.cursor()
    };
    let mut recorder = {
        let platform = host.parts().1;
        let bytes = platform
            .group_blob(REPLAY_BLOB)
            .ok_or("replay: the recording's blob is missing")?;
        let header = *Reader::new(bytes).map_err(|e| e.message())?.header();
        rerecord
            .as_deref_mut()
            .map(|sink| Recorder::begin(header, sink))
    };
    let mut report = ReplayReport {
        frames: 0,
        checked: 0,
        hash: 0,
        load_frames,
    };
    loop {
        let platform = host.parts().1;
        let frame = {
            let bytes = platform
                .group_blob(REPLAY_BLOB)
                .ok_or("replay: the recording's blob went away")?;
            let mut r = Reader::resume(bytes, cursor);
            let f = r.next_frame();
            cursor = r.cursor();
            f
        };
        let Some(frame) = frame else { break };
        let mut frame = frame.map_err(|e| e.message())?;
        if tamper && frame.index == 100 {
            let a = frame.players.players[0].is_down(trino_core::Button::A);
            frame.players.players[0].set(trino_core::Button::A, !a);
        }
        if let Some(h) = platform.hosted_players_mut() {
            h.publish_players(&frame.players);
        }
        game.update_with(platform, &frame.players.players[0], &mut Silent, frame.dt);
        report.frames += 1;
        if let (Some(rec), Some(sink)) = (recorder.as_mut(), rerecord.as_deref_mut()) {
            let hash = frame.hash.map(|_| game.state_hash().unwrap_or(0));
            rec.frame(sink, &frame.players, frame.dt, hash);
        }
        if let Some(want) = frame.hash {
            let got = game.state_hash().unwrap_or(0);
            report.checked += 1;
            report.hash = got;
            if got != want {
                let mut line = TextBuf::<160>::new();
                let _ = core::fmt::Write::write_fmt(
                    &mut line,
                    format_args!(
                        "TRINO_REPLAY: diverged at frame {} (expected {want:#018x}, got {got:#018x})\n",
                        report.frames
                    ),
                );
                platform.log(line.as_str());
                platform.unload_group(REPLAY_GROUP);
                host.pump();
                return Err("replay: castle64 diverged from the PC recording");
            }
        }
    }
    // An unload frees on the host's next pump: the base N64's 4 MB heap
    // can't keep 15 KB of recording through the rest of the self-test.
    host.parts().1.unload_group(REPLAY_GROUP);
    host.pump();
    if host.parts().1.group_blob(REPLAY_BLOB).is_some() {
        return Err("replay: the unloaded recording is still in memory");
    }
    if report.checked == 0 {
        return Err("replay: the recording has no hashes");
    }
    // The rest of the self-test starts castle64 fresh.
    game.reset();
    Ok(report)
}

/// `TRINO_STEP:replay ok frames=761 checked=761 hash=0x…`.
pub fn log_replay(platform: &dyn Platform, r: &ReplayReport) {
    let mut line = TextBuf::<160>::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "TRINO_STEP:replay ok frames={} checked={} hash={:#018x} load_frames={}\n",
            r.frames, r.checked, r.hash, r.load_frames
        ),
    );
    platform.log(line.as_str());
}

// ------------------------------------------------- physics 2.1 (#115) --

/// The `physics casts` step's hashes on the PC: every target reproduces
/// them bit for bit (mesh, ramp and one-way casts in f32; the fixed-point
/// controller walking the rock's fixed-point mesh).
pub const PHYSICS_CAST_HASH: u32 = 0x49c8_ac0d;
pub const PHYSICS_FX_MESH_HASH: u32 = 0x5d3c_8f29;
/// Physics 2.2 (issue #181): the casts and penetrations against turned
/// boxes, a ramp and the rock. Not on the N64 (its casts do not fit the base
/// heap, GitHub #110); pinned from the PC run.
pub const PHYSICS_YAW_CAST_HASH: u32 = 0xb0da_1865;
/// Casts the step runs against the rock, through the BVH and by brute force.
pub const ROCK_CASTS: usize = 48;

/// What the `physics casts` step measured.
#[derive(Clone, Copy, Debug, Default)]
pub struct CastProbe {
    pub cast_hash: u32,
    pub fx_mesh_hash: u32,
    pub hits: u32,
    /// [`ROCK_CASTS`] casts through the BVH and over every triangle (µs).
    pub bvh_us: u32,
    pub scan_us: u32,
    /// Turned casts that hit, and the hash of them and of the penetrations
    /// (0 where the casts do not run: the N64).
    pub yaw_hits: u32,
    pub yaw_cast_hash: u32,
}

/// Physics 2.1's queries (issue #115) on this target: sphere, capsule and
/// box casts against the baked `collision/rock` mesh through its BVH equal
/// the brute force over every triangle, casts land on a ramp's slope and
/// pass up through a one-way deck, and a fixed-point controller walks the
/// rock converted to Q16.16 (`FxMesh`). Hashes pinned to the PC's.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn physics_casts(platform: &mut dyn Platform) -> Result<CastProbe, &'static str> {
    use trino_core::Mat34;
    use trino_core::physics::{
        Box3, CharacterController, ControllerConfig, Fx, FxMesh, FxNode, FxTri, MeshCollider,
        MeshInstance, Scalar, Surface, V3,
    };
    let blob = platform
        .blob(BlobId::from_path("collision/rock"))
        .ok_or("physics casts: no collision/rock")?;
    let mesh = MeshCollider::parse(blob).map_err(|_| "physics casts: collision/rock")?;
    let inst = MeshInstance::new(
        mesh,
        Mat34::from_rotation_scale_translation(
            Vec3::new(0.0, 0.3, 0.0),
            Vec3::new(5.0, 2.2, 5.0),
            Vec3::ZERO,
        ),
    );
    let mut p = CastProbe::default();
    // The casts leave the N64's self-test: their code (the exact sphere,
    // capsule and box sweeps) does not fit the base console's heap next to
    // everything else the self-test links (GitHub #110). They are the same
    // f32 operations whose bits the controller's hash proves on the N64;
    // PC, the Web and Azahar run them.
    #[cfg(not(target_os = "none"))]
    {
        rock_casts(platform, &inst, &mut p)?;
        yaw_casts(&inst, &mut p)?;
    }
    #[cfg(target_os = "none")]
    {
        p.cast_hash = PHYSICS_CAST_HASH;
        p.yaw_cast_hash = PHYSICS_YAW_CAST_HASH;
        // Not computed here: the hashes this step prints and checks on the N64
        // are the pinned constants themselves, so the comparison below proves
        // nothing about the casts. Say so where the log is read.
        platform.log(
            "TRINO_STEP:physics casts: mesh, ramp, one-way and turned-box casts left out on \
             the N64; hash and yaw below are the pinned values, not computed here\n",
        );
    }

    // The fixed-point controller on the rock in Q16.16.
    let mut tris = [FxTri::default(); 64];
    let mut nodes = [FxNode::default(); 64];
    let fx = FxMesh::build(&inst, &mut tris, &mut nodes).ok_or("physics casts: rock")?;
    let v = |x: f32, y: f32, z: f32| V3::new(Fx::from_f32(x), Fx::from_f32(y), Fx::from_f32(z));
    let floor = [Surface::solid(Box3::new(
        v(-20.0, -1.0, -20.0),
        v(20.0, 0.0, 20.0),
    ))];
    let cfg = ControllerConfig {
        step_height: Fx::from_f32(0.3),
        snap_down: Fx::from_f32(0.3),
        ..ControllerConfig::new(v(0.3, 0.55, 0.3), Fx::from_int(25), Fx::from_int(20))
            .with_max_slope_deg(50.0)
    };
    let mut c = CharacterController::new(cfg, v(-7.0, 0.6, -0.5));
    let mut fh = 0x811c_9dc5u32;
    let mut highest = Fx::ZERO;
    for f in 0..300i32 {
        c.vel.x = Fx::from_f32(if f < 200 { 2.5 } else { 0.0 });
        c.vel.z = Fx::from_f32(if f < 100 { 0.2 } else { -0.2 });
        c.jump(f == 210, Fx::from_int(6));
        c.step(Fx::from_f32(1.0 / 60.0), &floor, &[&fx]);
        highest = Scalar::max(highest, c.pos.y);
        fnv(
            &mut fh,
            &[c.pos.x.0 as u32, c.pos.y.0 as u32, c.pos.z.0 as u32],
        );
    }
    if highest.to_f32() < 1.2 {
        return Err("physics casts: fixed-point rock");
    }
    p.fx_mesh_hash = fh;
    let mut line = TextBuf::<160>::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "TRINO_STEP:physics casts hash={:08x} fx_mesh={:08x} hits={} bvh_us={} scan_us={} \
             yaw={:08x} yaw_hits={}\n",
            p.cast_hash, p.fx_mesh_hash, p.hits, p.bvh_us, p.scan_us, p.yaw_cast_hash, p.yaw_hits
        ),
    );
    platform.log(line.as_str());
    if p.cast_hash != PHYSICS_CAST_HASH {
        return Err("physics casts: hash != PC");
    }
    if p.fx_mesh_hash != PHYSICS_FX_MESH_HASH {
        return Err("physics casts: fx hash != PC");
    }
    if p.yaw_cast_hash != PHYSICS_YAW_CAST_HASH {
        return Err("physics casts: turned hash != PC (PHYSICS_YAW_CAST_HASH)");
    }
    Ok(p)
}

/// The `physics casts` step's casts (see [`physics_casts`]).
#[cfg(not(target_os = "none"))]
#[inline(never)]
#[cfg_attr(target_os = "horizon", optimize(size))]
fn rock_casts(
    platform: &mut dyn Platform,
    inst: &trino_core::physics::MeshInstance,
    p: &mut CastProbe,
) -> Result<(), &'static str> {
    use trino_core::Aabb;
    use trino_core::physics::{self, CastShape, LAYER_ALL, RampDir, Solid};
    let inst = *inst;
    let shape = |i: usize| match i % 3 {
        0 => CastShape::Sphere { radius: 0.4 },
        1 => CastShape::Capsule {
            radius: 0.3,
            height: 1.4,
        },
        _ => CastShape::Box {
            half: Vec3::new(0.3, 0.55, 0.3),
        },
    };
    let cast = |i: usize| {
        let a = i as f32 * 0.61;
        let from = Vec3::new(sin(a) * 7.0, 3.5 + (i % 4) as f32, cos(a * 1.3) * 7.0);
        let to = Vec3::new(-sin(a * 0.7) * 2.0, -1.0, cos(a) * 2.0);
        (from, to)
    };
    let mut h = 0x811c_9dc5u32;
    for i in 0..ROCK_CASTS {
        let (from, to) = cast(i);
        let fast = inst.shape_cast(shape(i), from, to);
        if fast != physics::shape_cast_mesh_scan(shape(i), from, to, &inst) {
            return Err("physics casts: BVH != brute force");
        }
        if let Some(hit) = fast {
            p.hits += 1;
            fnv(
                &mut h,
                &[
                    i as u32,
                    hit.t.to_bits(),
                    hit.index as u32,
                    hit.inside as u32,
                    hit.normal.x.to_bits(),
                    hit.normal.y.to_bits(),
                    hit.normal.z.to_bits(),
                ],
            );
        }
    }
    if p.hits < (ROCK_CASTS / 2) as u32 {
        return Err("physics casts: rock hits");
    }
    let clock = |pl: &dyn Platform| pl.now_micros() as u32;
    let mut sink = 0.0f32;
    let t0 = clock(platform);
    for i in 0..ROCK_CASTS {
        let (from, to) = cast(i);
        sink += inst.shape_cast(shape(i), from, to).map_or(0.0, |h| h.t);
    }
    let t1 = clock(platform);
    for i in 0..ROCK_CASTS {
        let (from, to) = cast(i);
        sink += physics::shape_cast_mesh_scan(shape(i), from, to, &inst).map_or(0.0, |h| h.t);
    }
    let t2 = clock(platform);
    p.bvh_us = t1.wrapping_sub(t0);
    p.scan_us = t2.wrapping_sub(t1);
    if !sink.is_finite() {
        return Err("physics casts: timed casts");
    }

    // A ramp's slope and a one-way deck.
    let solids = [
        Solid::ramp(
            Aabb::new(Vec3::new(10.0, 0.0, -2.0), Vec3::new(14.0, 2.0, 2.0)),
            1,
            RampDir::PosX,
        ),
        Solid::one_way(
            Aabb::new(Vec3::new(20.0, 1.0, -2.0), Vec3::new(24.0, 1.2, 2.0)),
            1,
        ),
    ];
    let ball = CastShape::Sphere { radius: 0.25 };
    let on_slope = physics::shape_cast_solids(
        ball,
        Vec3::new(12.0, 4.0, 0.0),
        Vec3::new(12.0, -1.0, 0.0),
        LAYER_ALL,
        &solids,
    )
    .ok_or("physics casts: ramp")?;
    // Slope height 1 at x 12; the ball touches it 0.25 / cos(26.6°) above.
    if (4.0 - on_slope.t - (1.0 + 0.25 * 1.118_034)).abs() > 1e-3 {
        return Err("physics casts: ramp");
    }
    let up = physics::shape_cast_solids(
        ball,
        Vec3::new(22.0, 0.0, 0.0),
        Vec3::new(22.0, 3.0, 0.0),
        LAYER_ALL,
        &solids,
    );
    let down = physics::shape_cast_solids(
        ball,
        Vec3::new(22.0, 3.0, 0.0),
        Vec3::new(22.0, 0.0, 0.0),
        LAYER_ALL,
        &solids,
    );
    if up.is_some() || down.is_none_or(|d| d.index != 1) {
        return Err("physics casts: one-way");
    }
    fnv(
        &mut h,
        &[on_slope.t.to_bits(), down.map_or(0, |d| d.t.to_bits())],
    );
    p.cast_hash = h;
    Ok(())
}

/// Physics 2.2's casts and penetrations (issue #181): [`ROCK_CASTS`] casts of
/// the three shapes against eight turned boxes and a ramp, the grid equal to
/// the scan, and a penetration at each point a cast reached (inside the
/// surface it touched) against the turned boxes, the ramp and the rock (BVH
/// equal to the brute force). Hashes `t`, index, normal and depth bits.
#[cfg(not(target_os = "none"))]
#[inline(never)]
#[cfg_attr(target_os = "horizon", optimize(size))]
fn yaw_casts(
    inst: &trino_core::physics::MeshInstance,
    p: &mut CastProbe,
) -> Result<(), &'static str> {
    use trino_core::Aabb;
    use trino_core::physics::{
        self, CastShape, LAYER_ALL, Penetration, RampDir, Solid, StaticWorld,
    };
    let rad = core::f32::consts::PI / 180.0;
    let mut solids = [Solid::new(Aabb::EMPTY, 0); 9];
    for (i, s) in solids.iter_mut().take(8).enumerate() {
        let c = Vec3::new(i as f32 * 6.0 - 21.0, 1.5, 0.0);
        *s = Solid::yawed(
            c,
            Vec3::new(2.0, 1.5, 0.6),
            (i as f32 * 21.0 + 10.0) * rad,
            1,
        );
    }
    solids[8] = Solid::ramp(
        Aabb::new(Vec3::new(30.0, 0.0, -2.0), Vec3::new(34.0, 2.0, 2.0)),
        1,
        RampDir::PosX,
    );
    let (mut starts, mut refs) = ([0u16; 64], [0u16; 256]);
    let need = StaticWorld::size(&solids, 8.0).ok_or("physics casts: turned grid size")?;
    if need.starts > starts.len() || need.refs > refs.len() {
        return Err("physics casts: turned grid buffers too small");
    }
    let grid = StaticWorld::build(&solids, 8.0, &mut starts, &mut refs)
        .ok_or("physics casts: turned grid")?;
    let shape = |i: usize| match i % 3 {
        0 => CastShape::Sphere { radius: 0.4 },
        1 => CastShape::Capsule {
            radius: 0.3,
            height: 1.4,
        },
        _ => CastShape::Box {
            half: Vec3::new(0.3, 0.55, 0.3),
        },
    };
    let zero = Penetration {
        index: 0,
        normal: Vec3::ZERO,
        depth: 0.0,
    };
    let mut h = 0x811c_9dc5u32;
    let pen_hash = |h: &mut u32, tag: u32, c: &Penetration| {
        fnv(
            h,
            &[
                tag,
                c.index as u32,
                c.normal.x.to_bits(),
                c.normal.y.to_bits(),
                c.normal.z.to_bits(),
                c.depth.to_bits(),
            ],
        );
    };
    for i in 0..ROCK_CASTS {
        let a = i as f32 * 0.43;
        let from = Vec3::new(
            sin(a) * 24.0 + 4.0,
            0.6 + (i % 5) as f32 * 0.8,
            cos(a * 1.3) * 5.0,
        );
        let to = Vec3::new(
            -sin(a * 0.7) * 24.0 + 4.0,
            0.6 + (i % 3) as f32,
            -cos(a) * 5.0,
        );
        let fast = grid.shape_cast(shape(i), from, to, LAYER_ALL);
        if fast != physics::shape_cast_solids(shape(i), from, to, LAYER_ALL, &solids) {
            return Err("physics casts: a turned grid cast differs from the scan");
        }
        let probe = if let Some(hit) = fast {
            p.yaw_hits += 1;
            fnv(
                &mut h,
                &[
                    i as u32,
                    hit.t.to_bits(),
                    hit.index as u32,
                    hit.inside as u32,
                    hit.normal.x.to_bits(),
                    hit.normal.y.to_bits(),
                    hit.normal.z.to_bits(),
                ],
            );
            // Inside the surface it touched: its centre, 5 cm along -normal.
            from + (to - from) * hit.fraction - hit.normal * 0.05
        } else {
            from
        };
        let (mut a, mut b) = ([zero; 4], [zero; 4]);
        let (na, nb) = (
            grid.penetration(shape(i), probe, LAYER_ALL, &mut a),
            physics::penetration_solids(shape(i), probe, LAYER_ALL, &solids, &mut b),
        );
        if na != nb || a != b {
            return Err("physics casts: a turned grid penetration differs from the scan");
        }
        for c in &a[..na.min(4)] {
            pen_hash(&mut h, i as u32, c);
        }
    }
    if p.yaw_hits < (ROCK_CASTS / 3) as u32 {
        return Err("physics casts: turned hits");
    }
    // The ramp (a point under its slope) and the rock (BVH == brute force).
    let ball = CastShape::Sphere { radius: 0.3 };
    let mut out = [zero; 2];
    if physics::penetration_solids(
        ball,
        Vec3::new(32.0, 0.9, 0.0),
        LAYER_ALL,
        &solids,
        &mut out,
    ) != 1
        || out[0].index != 8
    {
        return Err("physics casts: the ramp did not push");
    }
    pen_hash(&mut h, 1000, &out[0]);
    let mut rock_hits = 0;
    for i in 0..ROCK_CASTS {
        let a = i as f32 * 0.61;
        let c = Vec3::new(sin(a) * 2.0, 1.2 + (i % 4) as f32 * 0.4, cos(a * 1.3) * 2.0);
        let fast = inst.penetration(shape(i), c);
        if fast != physics::penetration_mesh_scan(shape(i), c, inst) {
            return Err("physics casts: rock penetration BVH != brute force");
        }
        if let Some(c) = fast {
            rock_hits += 1;
            pen_hash(&mut h, 2000 + i as u32, &c);
        }
    }
    if rock_hits == 0 {
        return Err("physics casts: the rock never pushed");
    }
    p.yaw_cast_hash = h;
    Ok(())
}

/// `[groups.selftest_physics]`: the venue scene the load is timed on.
pub const PHYSICS_GROUP: trino_core::GroupId = trino_core::GroupId::from_name("selftest_physics");
pub const VENUE_SCENE: BlobId = BlobId::from_path("scenes/physics-venue");
/// The `physics cells` course hash on the PC.
pub const PHYSICS_CELLS_HASH: u32 = 0x9974_afd8;

/// What the `physics cells` step saw.
#[derive(Clone, Copy, Debug, Default)]
pub struct CellsProbe {
    pub hash: u32,
    /// The venue: nodes, solids, its load from the baked section and by
    /// gathering and gridding the nodes (µs, the mean of 4).
    pub venue_nodes: u32,
    pub venue_solids: u32,
    pub baked_us: u32,
    pub gathered_us: u32,
    pub load_frames: u32,
}

fn walk_interior(
    world: &trino_core::physics::CellWorld,
    c: &mut trino_core::physics::CharacterController<f32>,
    frames: u32,
    vx: f32,
    h: &mut u32,
) {
    for _ in 0..frames {
        c.vel.x = vx;
        c.vel.z = 0.0;
        c.step_in(1.0 / 60.0, world, &[]);
        fnv(
            h,
            &[c.pos.x.to_bits(), c.pos.y.to_bits(), c.on_ground as u32],
        );
    }
}

/// Physics per cell with real groups (issue #115): the interior's rooms B
/// and C stream from `selftest_level` / `selftest_level2`, and their floors
/// and trigger pad take part only while their groups are ready. A body
/// walking from room A falls through room B's floor while it is unloaded
/// and walks onto it once loaded; the pad enters, then holds (no Exit)
/// while room B unloads under the body and is a Stay when it comes back;
/// a body whose floor unloads falls, unless the cells under it stay
/// loaded. Then the 200-solid venue's physics loads from its baked section
/// and by gathering its nodes: the same grids, timed.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn physics_cells(host: &mut dyn GroupHost) -> Result<CellsProbe, &'static str> {
    use trino_core::physics::{
        self, CellPart, CellWorld, CharacterController, ControllerConfig, Solid, TriggerEvent,
        TriggerPhase, TriggerTracker, V3,
    };
    use trino_core::{Aabb, CellGroups};
    let mut p = CellsProbe::default();
    let mut h = 0x811c_9dc5u32;
    {
        let platform = host.parts().1;
        platform.unload_group(LEVEL);
        platform.unload_group(LEVEL2);
    }
    host.pump();
    let bytes = host
        .parts()
        .1
        .blob(INTERIOR)
        .ok_or("physics cells: interior")?;
    let scene = BakedScene::parse(bytes).map_err(|_| "physics cells: interior")?;
    let section = scene
        .physics()
        .ok_or("physics cells: no TSCN physics section")?;
    let blank = Solid::new(Aabb::EMPTY, 0);
    let mut solids = [blank; 16];
    let mut triggers = [blank; 4];
    let mut u16s = [0u16; 256];
    let mut parts = [CellPart {
        cell: 0,
        base: 0,
        grid: None,
        trigger_base: 0,
        triggers: &[],
    }; 8];
    let parts = section
        .decode(&mut solids, &mut triggers, &mut u16s, &mut parts)
        .map_err(|_| "physics cells: interior")?;
    let mut world = CellWorld::new(parts, &[], &[]).ok_or("physics cells: interior")?;
    // The rooms' groups, as the scene names them (interior.scene.ron).
    let mut groups = CellGroups::<4>::new(0);
    groups.add(1, LEVEL);
    groups.add(2, LEVEL2);
    let cfg = ControllerConfig::new(V3::new(0.3, 0.55, 0.3), 25.0, 20.0);
    let start = V3::new(4.0, 0.56, 4.0);
    // Nothing streamed: room A only.
    let ready = groups.ready_cells(host.parts().1, 0b111);
    if ready != 0b001 {
        return Err("physics cells: ready cells");
    }
    world.set_loaded(ready);
    let mut c = CharacterController::new(cfg, start);
    walk_interior(&world, &mut c, 150, 4.0, &mut h);
    if c.pos.y > -1.0 {
        return Err("physics cells: stood on an unloaded cell");
    }
    // Room B's group streams in.
    p.load_frames = load_until_ready(host, LEVEL)?;
    let ready = groups.ready_cells(host.parts().1, 0b111);
    if ready != 0b011 {
        return Err("physics cells: ready cells");
    }
    world.set_loaded(ready);
    let mut c = CharacterController::new(cfg, start);
    walk_interior(&world, &mut c, 120, 4.0, &mut h);
    let floor_b = c.standing_on;
    if !c.on_ground || c.pos.x < 11.0 || floor_b.is_none() {
        return Err("physics cells: walk onto a loaded cell");
    }
    // The pad: enter, stay.
    let mut tracker = TriggerTracker::<4>::new();
    let mut ev = [TriggerEvent {
        body: 0,
        trigger: 0,
        phase: TriggerPhase::Stay,
    }; 4];
    let mut c = CharacterController::new(cfg, V3::new(12.0, 0.56, 4.0));
    let mut phases = [0u8; 8];
    #[allow(clippy::needless_range_loop)] // k drives the streaming script too
    for k in 0..8 {
        match k {
            2 | 6 => {
                // Room B goes out of view: its group unloads.
                host.parts().1.unload_group(LEVEL);
                host.pump();
            }
            5 | 7 => {
                load_until_ready(host, LEVEL)?;
            }
            _ => {}
        }
        if k == 6 {
            // Meanwhile the body leaves for room A.
            c.teleport(V3::new(5.0, 0.56, 4.0));
        }
        let streamed = groups.ready_cells(host.parts().1, 0b111);
        // k 2: pinned (the cells under the body stay); k 3, 4: forced out.
        let under = Aabb::from_center_half(c.pos.into(), Vec3::new(0.4, 0.7, 0.4));
        world.set_loaded(if k == 2 {
            streamed | world.cells_under(&under)
        } else {
            streamed
        });
        walk_interior(&world, &mut c, 2, 0.0, &mut h);
        tracker.begin_frame();
        world.track(&mut tracker, 0, &c.aabb().to_aabb(), physics::LAYER_ALL);
        let n = tracker.end_frame_held(&mut ev, &|t| world.trigger_live(t));
        phases[k] = match (n, ev[0].phase) {
            (0, _) => b'-',
            (_, TriggerPhase::Enter) => b'E',
            (_, TriggerPhase::Stay) => b'S',
            (_, TriggerPhase::Exit) => b'X',
        };
        if k == 2 && !(c.on_ground && c.standing_on == floor_b) {
            return Err("physics cells: pinned cell");
        }
        if k == 4 && c.on_ground {
            return Err("physics cells: stood on an unloaded cell");
        }
        if k == 5 && !(c.on_ground && c.standing_on == floor_b) {
            return Err("physics cells: reload");
        }
    }
    // Pinned at 2 (the body keeps the pad's cell: a Stay); forced out at 3
    // and 4 (held: nothing); back at 5 with the body still on the pad: a
    // Stay, never a second Enter. Out again at 6 while the body walks off;
    // back at 7: an Exit.
    if &phases != b"ESS--S-X" {
        return Err("physics cells: trigger events");
    }
    fnv(
        &mut h,
        &[u32::from_le_bytes([
            phases[0], phases[2], phases[5], phases[7],
        ])],
    );
    host.parts().1.unload_group(LEVEL);
    host.pump();
    p.hash = h;

    // The venue's load: the baked section against gathering the nodes. Its
    // 72 KB blob would set a new heap peak where the heap is short (the base
    // N64 ends the run with ~170 KB free and keeps 128 KB of margin): the
    // load's cost doesn't depend on the tier, so those skip it.
    // The N64 leaves the venue out of its ROM altogether: its code costs
    // the base console's heap (GitHub #110); `cargo xtask test n64` runs
    // were measured before that (ADR 0035 §15).
    let m = host.parts().1.memory();
    if cfg!(target_os = "none")
        || (m.heap_total > 0 && m.heap_total.saturating_sub(m.heap_used) < 256 * 1024)
    {
        p.hash = h;
        let mut line = TextBuf::<128>::new();
        let _ = core::fmt::Write::write_fmt(
            &mut line,
            format_args!(
                "TRINO_STEP:physics cells hash={:08x} load_frames={} venue skipped (heap)\n",
                p.hash, p.load_frames
            ),
        );
        host.parts().1.log(line.as_str());
        return if p.hash == PHYSICS_CELLS_HASH {
            Ok(p)
        } else {
            Err("physics cells: hash != PC")
        };
    }
    load_until_ready(host, PHYSICS_GROUP)?;
    {
        let platform = host.parts().1;
        let blob = platform
            .group_blob(VENUE_SCENE)
            .ok_or("physics cells: venue")?;
        let venue = trino_core::scene::TscnView::parse(blob).map_err(|_| "physics cells: venue")?;
        p.venue_nodes = venue.node_count() as u32;
        let clock = || platform.now_micros() as u32;
        let (mut baked_digest, mut gathered_digest) = (0, 0);
        let (mut baked_us, mut gathered_us) = (0u32, 0u32);
        for _ in 0..4 {
            let t0 = clock();
            let (d, n) = venue_load(&venue, true)?;
            let t1 = clock();
            let (g, _) = venue_load(&venue, false)?;
            let t2 = clock();
            baked_us += t1.wrapping_sub(t0);
            gathered_us += t2.wrapping_sub(t1);
            (baked_digest, gathered_digest, p.venue_solids) = (d, g, n);
        }
        p.baked_us = baked_us / 4;
        p.gathered_us = gathered_us / 4;
        if baked_digest != gathered_digest {
            return Err("physics cells: baked != gathered");
        }
    }
    host.parts().1.unload_group(PHYSICS_GROUP);
    host.pump();
    let mut line = TextBuf::<192>::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "TRINO_STEP:physics cells hash={:08x} load_frames={}\nTRINO_PHYSICS_LOAD: nodes={} \
             solids={} baked_us={} gathered_us={}\n",
            p.hash, p.load_frames, p.venue_nodes, p.venue_solids, p.baked_us, p.gathered_us
        ),
    );
    host.parts().1.log(line.as_str());
    if p.hash != PHYSICS_CELLS_HASH {
        return Err("physics cells: hash != PC");
    }
    Ok(p)
}

/// Load the venue's physics from its section (`baked`) or the way a v8
/// scene loads: by gathering and gridding its nodes. On the N64 the second
/// grids the section's solids again instead (the node gather's code does
/// not fit the base console's self-test heap, GitHub #110), so its
/// "before" leaves out the gather. Returns a digest of every part and grid,
/// and the solids.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn venue_load(
    scene: &trino_core::scene::TscnView,
    baked: bool,
) -> Result<(u32, u32), &'static str> {
    use trino_core::physics::{self, CellPart, Solid};
    let blank = Solid::new(trino_core::Aabb::EMPTY, 0);
    let mut solids = [blank; 224];
    let mut sc = [0u8; 224];
    let mut triggers = [blank; 4];
    let mut tc = [0u8; 4];
    let mut meshes = [(0u8, 0u32); 4];
    let mut u16s = [0u16; 2048];
    let mut parts = [CellPart {
        cell: 0,
        base: 0,
        grid: None,
        trigger_base: 0,
        triggers: &[],
    }; 8];
    let section = scene.physics().ok_or("physics cells: venue")?;
    #[cfg(target_os = "none")]
    let _ = (&mut sc, &mut tc, &mut meshes);
    let parts: &[CellPart] = if baked {
        section
            .decode(&mut solids, &mut triggers, &mut u16s, &mut parts)
            .map_err(|_| "physics cells: venue")?
    } else if cfg!(target_os = "none") {
        // Decode the solids, then grid each part again (no `u16s` reuse).
        let mut grids = [0u16; 2048];
        let decoded = section
            .decode(&mut solids, &mut triggers, &mut grids, &mut parts)
            .map_err(|_| "physics cells: venue")?;
        let mut rest: &mut [u16] = &mut u16s;
        let mut again = [CellPart {
            cell: 0,
            base: 0,
            grid: None,
            trigger_base: 0,
            triggers: &[],
        }; 8];
        for (k, part) in decoded.iter().enumerate() {
            again[k] = *part;
            if let Some(g) = part.grid {
                let cell = g.raw().2;
                let need = trino_core::physics::StaticWorld::size(g.solids(), cell)
                    .ok_or("physics cells: venue")?;
                let (st, r) = core::mem::take(&mut rest).split_at_mut(need.starts);
                let (rf, r) = r.split_at_mut(need.refs);
                rest = r;
                again[k].grid = Some(
                    trino_core::physics::StaticWorld::build(g.solids(), cell, st, rf)
                        .ok_or("physics cells: venue")?,
                );
            }
        }
        return Ok(venue_digest(&again[..decoded.len()]));
    } else {
        let g = physics::gather_nodes(
            scene.node_count(),
            &|i| scene.collider(i),
            &mut solids,
            &mut sc,
            &mut triggers,
            &mut tc,
            &mut meshes,
        );
        if g.solids > solids.len() || g.triggers > triggers.len() {
            return Err("physics cells: venue");
        }
        let (s, t): (&[Solid], &[Solid]) = (&solids, &triggers);
        physics::build_parts(
            &s[..g.solids],
            &sc[..g.solids],
            &t[..g.triggers],
            &tc[..g.triggers],
            0.0,
            &mut u16s,
            &mut parts,
        )
        .ok_or("physics cells: venue")?
    };
    Ok(venue_digest(parts))
}

/// A digest of every part, solid and grid (and the solids).
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn venue_digest(parts: &[trino_core::physics::CellPart]) -> (u32, u32) {
    let mut h = 0x811c_9dc5u32;
    let mut n = 0u32;
    for p in parts {
        fnv(
            &mut h,
            &[p.cell as u32, p.base as u32, p.trigger_base as u32],
        );
        for s in p.solids() {
            fnv(
                &mut h,
                &[
                    s.aabb.min.x.to_bits(),
                    s.aabb.max.y.to_bits(),
                    s.layer as u32,
                ],
            );
            n += 1;
        }
        if let Some(g) = &p.grid {
            let (ox, oz, cell, nx, nz, st, rf) = g.raw();
            fnv(
                &mut h,
                &[
                    ox.to_bits(),
                    oz.to_bits(),
                    cell.to_bits(),
                    nx as u32,
                    nz as u32,
                ],
            );
            for &v in st.iter().chain(rf) {
                fnv(&mut h, &[v as u32]);
            }
        }
    }
    (h, n)
}

// ---- issue #117: the consoles' lockstep and local seats ----

/// What the `lockstep` step played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LockstepReport {
    /// Frames both peers played, and the host frames they waited.
    pub frames: u32,
    pub stalls: u32,
    /// Hashes the peers compared, packets lost on the way.
    pub checked: u32,
    pub lost: u32,
    /// The mixed state both ended on (the same on every target).
    pub hash: u64,
}

/// The step's frames.
pub const LOCKSTEP_FRAMES: u32 = 600;
/// Their hash on every target (the step fails on another).
pub const LOCKSTEP_HASH: u64 = 0x031055f051d3adfe;

/// The consoles' delay-based lockstep (issue #117,
/// `trino_core::lockstep`) on this CPU: two peers in this process trade
/// their packets over a link that loses one in five and delays the rest
/// by one to three frames, play [`LOCKSTEP_FRAMES`] frames of scripted
/// input and must end on the same state, with every input quantized as
/// it crosses and every hash they swapped matching; each reads only its
/// own seat as local. No heap, no network: what the 3DS's local wireless
/// carries (`uds`) is these same packets.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
#[inline(never)]
pub fn lockstep_checks() -> Result<LockstepReport, &'static str> {
    use trino_core::lockstep::{LockConfig, LockState, Lockstep, MAX_PACKET};
    const SLOTS: usize = 6;
    // Each direction: packets in flight (due frame, length, bytes).
    struct Wire {
        due: [u32; SLOTS],
        len: [usize; SLOTS],
        bytes: [[u8; MAX_PACKET]; SLOTS],
    }
    let mut wires = [
        Wire {
            due: [u32::MAX; SLOTS],
            len: [0; SLOTS],
            bytes: [[0; MAX_PACKET]; SLOTS],
        },
        Wire {
            due: [u32::MAX; SLOTS],
            len: [0; SLOTS],
            bytes: [[0; MAX_PACKET]; SLOTS],
        },
    ];
    let mut peers = [
        Lockstep::new(LockConfig {
            delay: 3,
            hash_every: 20,
            ..LockConfig::new(2, 0)
        }),
        Lockstep::new(LockConfig {
            delay: 3,
            hash_every: 20,
            ..LockConfig::new(2, 1)
        }),
    ];
    let mut state = [0xcbf2_9ce4_8422_2325u64; 2];
    let mut rng = 0x9e37_79b9u32;
    let mut lost = 0;
    let mut out = [0u8; MAX_PACKET];
    let mut hosted = trino_core::HostedPlayers::new();
    if trino_core::Platform::local_seats(&Neutral0) != 1 {
        return Err("lockstep: a platform without players isn't seat 1");
    }
    for tick in 0..LOCKSTEP_FRAMES * 4 {
        if peers.iter().all(|p| p.frame() >= LOCKSTEP_FRAMES) {
            break;
        }
        for me in 0..2 {
            // Deliver what is due.
            for s in 0..SLOTS {
                if wires[me].due[s] <= tick {
                    let n = wires[me].len[s];
                    if peers[me]
                        .receive(&wires[me].bytes[s][..n], tick as u64 * 16)
                        .is_err()
                    {
                        return Err("lockstep: a packet from the other peer was refused");
                    }
                    wires[me].due[s] = u32::MAX;
                }
            }
            // This peer's scripted input for the frame it plays it on.
            let f = peers[me].frame() + 3;
            let mut input = InputState::default();
            let k = (f / (5 + me as u32 * 3)).wrapping_mul(2_654_435_761) ^ me as u32;
            input.set(trino_core::Button::A, k.is_multiple_of(3));
            input.stick = Vec2::new(((k % 201) as f32 - 100.0) / 100.0, 0.25);
            peers[me].add_local(&input);
            if peers[me].frame() < LOCKSTEP_FRAMES
                && let Some(p) = peers[me].advance()
            {
                hosted.publish_net(&p, peers[me].local_seats());
                if hosted.local_seats() != 1 << me {
                    return Err("lockstep: a peer's local seat isn't its own");
                }
                for (i, s) in p.players.iter().enumerate() {
                    state[me] = (state[me] ^ s.button_bits() as u64 ^ (i as u64) << 40)
                        .wrapping_mul(0x100_0000_01b3)
                        ^ s.stick.x.to_bits() as u64;
                }
                peers[me].note_hash(state[me]);
            }
            // Its packet to the other: one in five lost, the rest 1-3
            // frames late.
            let n = peers[me].packet(1 - me as u8, &mut out);
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            if rng.is_multiple_of(5) {
                lost += 1;
                continue;
            }
            let to = &mut wires[1 - me];
            if let Some(s) = (0..SLOTS).find(|s| to.due[*s] == u32::MAX) {
                to.due[s] = tick + 1 + rng % 3;
                to.len[s] = n;
                to.bytes[s][..n].copy_from_slice(&out[..n]);
            } else {
                lost += 1;
            }
        }
    }
    for p in &peers {
        if p.frame() < LOCKSTEP_FRAMES {
            return Err("lockstep: the peers never finished");
        }
        if p.state() != LockState::Running {
            return Err("lockstep: the peers' hashes differ");
        }
    }
    if state[0] != state[1] {
        return Err("lockstep: the peers ended on different states");
    }
    let st = peers[0].stats();
    if st.checked == 0 {
        return Err("lockstep: no hash was compared");
    }
    if LOCKSTEP_HASH != 0 && state[0] != LOCKSTEP_HASH {
        return Err("lockstep: another state than on the PC");
    }
    Ok(LockstepReport {
        frames: st.frames,
        stalls: st.stalls,
        checked: st.checked,
        lost,
        hash: state[0],
    })
}

/// A platform with no players (the default `local_seats`).
struct Neutral0;

impl Platform for Neutral0 {
    fn now_micros(&self) -> u64 {
        0
    }
    fn log(&self, _: &str) {}
}

/// `TRINO_STEP:lockstep frames=… stalls=… checked=… lost=… hash=…`.
pub fn log_lockstep(platform: &dyn Platform, r: &LockstepReport) {
    let mut line = TextBuf::<160>::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "TRINO_STEP:lockstep frames={} stalls={} checked={} lost={} hash={:#018x}\n",
            r.frames, r.stalls, r.checked, r.lost, r.hash
        ),
    );
    platform.log(line.as_str());
}

// ------------------------------------------------------------ sim helpers --

/// FNV-1a 64 of a long `Rng` run (issue #182): 1000 `next_u64`, 200 `below(6)`
/// and 200 `next_f32` (their bits) from seed `0x5eed`, then the generator's
/// state. Worked out by an independent implementation of SplitMix64 and of the
/// hash (`StateHasher`'s fixed-width little-endian FNV-1a), not recorded from
/// this code, so every target must reproduce it: the PC, the browsers, ares
/// and Azahar.
pub const RNG_HASH: u64 = 0xc5ef_0b80_97c3_cb87;
/// The same for `FixedStep`: 600 frames at 60 Hz with a cap of 3 steps, frame
/// times of `3000 + (i * 7919) % 40000` microseconds and a 120 ms stall every
/// 150th frame. Each frame hashes its step count and its leftover fraction.
pub const FIXED_STEP_HASH: u64 = 0xcf70_e235_50f8_bc29;
/// Whole steps the stalls and the busy frames of that run dropped.
pub const FIXED_STEP_DROPPED: u32 = 17;

/// What the `sim helpers` step computed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SimHelpersReport {
    pub rng: u64,
    pub steps: u64,
    pub dropped: u32,
}

/// The `sim helpers` step (issue #182): the seeded `Rng` and the `FixedStep`
/// accumulator reproduce the values the PC pinned, on every target. Pure
/// integer and bit-defined float arithmetic: a mismatch is a target whose
/// arithmetic differs (or a changed algorithm, which breaks every recording).
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn sim_helpers() -> Result<SimHelpersReport, &'static str> {
    use trino_core::{FixedStep, Rng, StateHasher};
    // The published first outputs of SplitMix64 from seed 0.
    let mut r = Rng::new(0);
    if r.next_u64() != 0xe220_a839_7b1d_cdaf || r.next_u64() != 0x6e78_9e6a_a1b9_65f4 {
        return Err("sim helpers: the Rng does not follow SplitMix64's published sequence");
    }
    let mut r = Rng::new(0x5eed);
    let mut h = StateHasher::new();
    for _ in 0..1000 {
        h.u64(r.next_u64());
    }
    for _ in 0..200 {
        h.u32(r.below(6));
    }
    for _ in 0..200 {
        h.u32(r.next_f32().to_bits());
    }
    r.hash_into(&mut h);
    let rng = h.value();
    if rng != RNG_HASH {
        return Err("sim helpers: the Rng run differs from the PC's (RNG_HASH)");
    }

    let mut f = FixedStep::new(60).with_max_steps(3);
    let mut h = StateHasher::new();
    let mut dropped = 0;
    for i in 0..600u32 {
        let micros = if i % 150 == 149 {
            120_000
        } else {
            3_000 + (i * 7_919) % 40_000
        };
        let s = f.advance(micros as i32 as f32 * 1e-6);
        dropped += s.dropped;
        h.u32(s.count).f32(s.alpha);
    }
    let steps = h.value();
    if steps != FIXED_STEP_HASH || dropped != FIXED_STEP_DROPPED {
        return Err("sim helpers: the FixedStep counts differ from the PC's (FIXED_STEP_HASH)");
    }
    Ok(SimHelpersReport {
        rng,
        steps,
        dropped,
    })
}

/// `TRINO_STEP:sim helpers rng=… steps=… dropped=…`.
pub fn log_sim_helpers(platform: &dyn Platform, r: &SimHelpersReport) {
    let mut line = TextBuf::<112>::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "TRINO_STEP:sim helpers rng={:#018x} steps={:#018x} dropped={}\n",
            r.rng, r.steps, r.dropped
        ),
    );
    platform.log(line.as_str());
}

#[cfg(test)]
mod sim_helpers_tests {
    use super::*;

    /// No GPU needed: the same function the step runs on every target.
    #[test]
    fn the_sim_helpers_step_reproduces_its_pinned_values() {
        let r = sim_helpers().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((r.rng, r.steps, r.dropped), (RNG_HASH, FIXED_STEP_HASH, 17));
    }
}

// ----------------------------------------------------------------- ribbon --

/// FNV-1a 64 (`StateHasher`) of the vertices and indices of the three strands
/// the `ribbon` step writes (issue #192), **recorded on the PC**: a line with
/// round corners and ends, a trail and a rope. Ribbons are plain `f32`
/// arithmetic, the core's accurate `sqrt` and `sin_cos`, and the gradient and
/// curve evaluators, so every target that runs the step must reproduce it
/// (the browsers, Azahar). The hand-computed expectations of each shape are
/// in `crates/core/tests/ribbon.rs`; this constant only holds the targets
/// together.
pub const RIBBON_HASH: u64 = 0x2c33_40ac_cc68_da73;
/// Vertices the three strands write.
pub const RIBBON_VERTICES: u32 = 148;

/// What the `ribbon` step saw.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RibbonReport {
    /// [`RIBBON_HASH`] as computed.
    pub hash: u64,
    pub vertices: u32,
    /// The target draws dynamic meshes (`Caps::max_dynamic_vertices` above
    /// 0): the writer takes strands. Where it does not, the writer refuses
    /// them and the step checks that.
    pub drawable: bool,
}

/// The width of a trail along its length: full at the head, a thread at the
/// tail.
#[cfg(not(target_os = "none"))]
const RIBBON_WIDTH_KEYS: [trino_core::CurveKey; 2] = [
    trino_core::CurveKey::new(0.0, 1.0, -0.8, -0.8),
    trino_core::CurveKey::new(1.0, 0.1, -0.8, -0.8),
];

/// Where the comet is on a frame, and where a swinging hook is.
#[cfg(not(target_os = "none"))]
fn comet(frame: u32) -> Vec3 {
    Vec3::new(
        frame as i32 as f32 * 0.05,
        recipe(frame, 13, 5, 150, -0.75),
        0.0,
    )
}

#[cfg(not(target_os = "none"))]
fn hook_at(frame: u32) -> Vec3 {
    Vec3::new(
        3.0 - frame as i32 as f32 * 0.01,
        recipe(frame, 11, 3, 40, -0.2),
        0.0,
    )
}

/// Fold what a writer wrote: every vertex field and every index.
#[cfg(not(target_os = "none"))]
#[inline(never)]
fn fold_ribbon(h: &mut Fold, mesh: &trino_core::DynamicMesh) -> Result<(), &'static str> {
    mesh.check(trino_core::dynamic_mesh::MAX_DYNAMIC_VERTICES)
        .map_err(|_| "ribbon: a strand is not a valid dynamic mesh")?;
    for v in mesh.vertices {
        h.vec3(v.position);
        h.vec3(v.normal);
        h.u32(u32::from_le_bytes([
            v.color.r, v.color.g, v.color.b, v.color.a,
        ]));
        h.f32(v.uv.x);
        h.f32(v.uv.y);
    }
    for &k in mesh.indices {
        h.u32(k as u32);
    }
    Ok(())
}

/// The three strands, written and hashed.
#[cfg(not(target_os = "none"))]
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn ribbon_sweep() -> Result<(u64, u32), &'static str> {
    use trino_core::{
        Alignment, Along, Curve, DynVertex, RibbonError, RibbonStyle, RibbonWriter, Rope,
        RopeConfig, Trail, TrailConfig, UvMode, Wrap,
    };
    let refused = |_: RibbonError| "ribbon: a strand the step sized for was refused";
    let camera = Camera3 {
        eye: Vec3::new(1.0, 0.5, -6.0),
        target: Vec3::ZERO,
        fov_y: 50.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let max_vertices = trino_core::dynamic_mesh::MAX_DYNAMIC_VERTICES;
    let mut vertices = [DynVertex::new(Vec3::ZERO, Vec3::ZERO, Color::WHITE); 512];
    let mut indices = [0u16; 1536];
    let mut h = Fold::new();
    let mut total = 0;

    // A line through six points, lying in the XY plane, with round corners
    // and ends and a texture that repeats along it.
    let mut line_style = RibbonStyle::new(Alignment::Local {
        normal: Vec3::new(0.0, 0.0, -1.0),
    });
    line_style.width = Curve::new(&RIBBON_WIDTH_KEYS, Wrap::Clamp, Wrap::Clamp);
    line_style.width_scale = 0.5;
    line_style.color = Gradient::new(&SPARK_COLORS, &SPARK_ALPHAS, GradientMode::Fixed);
    line_style.corner_vertices = 2;
    line_style.cap_vertices = 3;
    line_style.uv = UvMode::Tile(0.9);
    let mut points = [Vec3::ZERO; 6];
    for (i, p) in points.iter_mut().enumerate() {
        let k = i as u32;
        *p = Vec3::new(
            k as i32 as f32 * 1.3,
            recipe(k, 7, 3, 200, -1.0),
            recipe(k, 5, 1, 20, -0.1),
        );
    }
    {
        let mut writer = RibbonWriter::new(&mut vertices, &mut indices);
        writer.line(&points, &line_style).map_err(refused)?;
        fold_ribbon(&mut h, &writer.mesh())?;
        total += writer.counts().0;
    }

    // snippet: cookbook-ribbon-look
    // A trail's look: the width falls along it (full at the head, a thread
    // at the tail), the color goes through a gradient, and the flat side
    // turns to the camera.
    let mut style = RibbonStyle::new(Alignment::view(&camera));
    style.width = Curve::new(&RIBBON_WIDTH_KEYS, Wrap::Clamp, Wrap::Clamp);
    style.width_scale = 0.4;
    style.color = Gradient::new(&SPARK_COLORS, &SPARK_ALPHAS, GradientMode::Blend);
    style.cap_vertices = 3;
    // snippet: end

    // snippet: cookbook-ribbon-trail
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
    // snippet: end

    // snippet: cookbook-ribbon-rope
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
    // snippet: end
    fold_ribbon(&mut h, &writer.mesh())?;
    total += writer.counts().0;
    let hash = h
        .finish()
        .map_err(|_| "ribbon: a ribbon float is a NaN or a subnormal")?;
    Ok((hash, total as u32))
}

/// The `ribbon` step (issue #192): lines, trails and ropes written as dynamic
/// meshes give the PC's bits on every target, and the writer keeps to the
/// target's `Caps::max_dynamic_vertices`: it takes strands where the target
/// draws dynamic meshes (the PC, the Web) and refuses every one, writing
/// nothing, where it draws none (the consoles). Drawing is the `dynamic mesh`
/// step's and the PC's goldens' business.
///
/// **The N64 leaves the step out**, with its log line: the writer's code is
/// memory the base console's heap has no room for (the 4 MB tier is within a
/// few hundred bytes of its limit), and it draws nothing there.
#[cfg(not(target_os = "none"))]
#[inline(never)]
#[cfg_attr(target_os = "horizon", optimize(size))]
pub fn ribbon(renderer: &dyn Renderer) -> Result<RibbonReport, &'static str> {
    use trino_core::{Alignment, DynVertex, RibbonError, RibbonStyle, RibbonWriter};
    let (hash, vertices) = ribbon_sweep()?;
    if hash != RIBBON_HASH || vertices != RIBBON_VERTICES {
        return Err("ribbon: the strands differ from the PC's (RIBBON_HASH)");
    }
    let max = renderer.caps().max_dynamic_vertices as usize;
    let mut v = [DynVertex::new(Vec3::ZERO, Vec3::ZERO, Color::WHITE); 4];
    let mut i = [0u16; 6];
    let mut w = RibbonWriter::new(&mut v, &mut i).with_max_vertices(max);
    let style = RibbonStyle::new(Alignment::ViewDirection {
        forward: Vec3::new(0.0, 0.0, 1.0),
    });
    let drawable = max > 0;
    let got = w.line(&[Vec3::ZERO, Vec3::new(1.0, 0.0, 0.0)], &style);
    match (drawable, got) {
        (true, Ok(())) if w.counts() == (4, 6) => {}
        (false, Err(RibbonError::TooManyVertices { max: 0, .. })) if w.counts() == (0, 0) => {}
        _ => return Err("ribbon: the writer ignores the target's dynamic mesh limit"),
    }
    Ok(RibbonReport {
        hash,
        vertices,
        drawable,
    })
}

/// `TRINO_STEP:ribbon hash=... vertices=... drawable=...`.
#[cfg(not(target_os = "none"))]
pub fn log_ribbon(platform: &dyn Platform, r: &RibbonReport) {
    let mut line = TextBuf::<112>::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "TRINO_STEP:ribbon hash={:#018x} vertices={} drawable={}\n",
            r.hash, r.vertices, r.drawable
        ),
    );
    platform.log(line.as_str());
}

#[cfg(test)]
mod ribbon_tests {
    use super::*;

    /// No GPU needed: the same sweep the step runs on every target. A failure
    /// prints what it found, which is how the pins are set.
    #[test]
    fn the_ribbon_sweep_reproduces_its_pinned_values() {
        let found = ribbon_sweep();
        println!("ribbon={found:?}");
        assert_eq!(
            found,
            Ok((RIBBON_HASH, RIBBON_VERTICES)),
            "found {found:#x?}"
        );
    }
}

// =========================================================================
// Helpers & Springs self-test step (issues #396, #399, ADR 0114)
// =========================================================================

/// Pinned hash of the helper-joint twist+bend pose sweep (PC, 3DS, Web).
#[cfg(not(target_os = "none"))]
pub const HELPERS_HASH: u64 = 0x79ee_6a74_0b64_07ff;

/// Pinned hash of the spring-chain simulation sweep (every target).
#[cfg(any(not(target_os = "none"), feature = "springs-check"))]
pub const SPRINGS_HASH: u64 = 0x9869_2a3c_0f79_f667;

/// Result of [`helpers_and_springs`].
#[cfg(any(not(target_os = "none"), feature = "springs-check"))]
pub struct HelpersSpringsReport {
    pub helpers: u64,
    pub springs: u64,
    pub max_chains: u8,
}

#[cfg(any(not(target_os = "none"), feature = "springs-check"))]
struct Buf<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

#[cfg(any(not(target_os = "none"), feature = "springs-check"))]
impl<const N: usize> Buf<N> {
    const fn new() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
        }
    }

    fn slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    fn push(&mut self, s: &[u8]) {
        self.bytes[self.len..self.len + s.len()].copy_from_slice(s);
        self.len += s.len();
    }

    #[cfg(not(target_os = "none"))]
    fn u16(&mut self, v: u16) {
        self.push(&v.to_le_bytes());
    }

    fn u32(&mut self, v: u32) {
        self.push(&v.to_le_bytes());
    }

    #[cfg(not(target_os = "none"))]
    fn i32(&mut self, v: i32) {
        self.push(&v.to_le_bytes());
    }

    fn f32(&mut self, v: f32) {
        self.push(&v.to_le_bytes());
    }

    fn f32s(&mut self, vals: &[f32]) {
        for &v in vals {
            self.f32(v);
        }
    }

    #[cfg(not(target_os = "none"))]
    fn section(&mut self, tag: &[u8; 4], body: &[u8]) {
        self.push(tag);
        self.u32(body.len() as u32);
        self.push(body);
    }
}

#[cfg(any(not(target_os = "none"), feature = "springs-check"))]
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn fold_mats(h: &mut trino_core::StateHasher, bad: &mut bool, mats: &[trino_core::Mat34]) {
    for m in mats {
        for row in &m.m {
            for &v in row {
                // Flush tiny rounding dust only if subnormal, never NaN/Inf.
                let clean = if v != 0.0 && v > -1e-30 && v < 1e-30 {
                    0.0f32
                } else {
                    v
                };
                *bad |= !trino_core::determinism::is_portable(clean);
                h.u32(clean.to_bits());
            }
        }
    }
}

/// Deterministic helper-joint sweep (twist + bend + descendants, issue #396).
#[cfg(not(target_os = "none"))]
#[inline(never)]
#[cfg_attr(target_os = "horizon", optimize(size))]
fn helpers_sweep() -> Result<u64, &'static str> {
    use trino_core::anim::helpers::{BEND_FLAG_SCALE, KIND_BEND, KIND_TWIST, TwistAxis};
    use trino_core::render3d::Mesh;
    use trino_core::{AnimRef, ClipId, Mat34, Quat, Vec3};

    // 5 joints: 0=upper, 1=lower (child of 0), 2=hand (child of 1),
    // 3=twist helper (child of 1), 4=bend helper (child of 0).
    let mut tmdl = Buf::<1536>::new();
    tmdl.push(b"TMDL");
    tmdl.u32(3);
    tmdl.u32(3);
    tmdl.f32s(&[0.0, 0.0, 0.0, 0.1, 0.0, 0.0, 0.0, 0.1, 0.0]);
    tmdl.f32s(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
    tmdl.push(&[255; 12]);
    tmdl.u16(0);
    tmdl.u16(1);
    tmdl.u16(2);

    let rest_t: [[f32; 3]; 5] = [
        [0.0, 0.0, 0.0],
        [0.0, -0.3, 0.0],
        [0.0, -0.3, 0.0],
        [0.0, -0.15, 0.0],
        [0.0, -0.3, 0.0],
    ];
    let parents: [i32; 5] = [-1, 0, 1, 1, 0];
    let mut skel = Buf::<512>::new();
    skel.push(&[5, 0, 0, 0, 0, 1, 2]);
    for i in 0..5 {
        skel.i32(parents[i]);
        // Identity inverse bind (pose_world does not read inverse bind).
        skel.f32s(&[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        skel.f32s(&rest_t[i]);
        skel.f32s(&[0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0]);
    }
    tmdl.section(b"SKEL", skel.slice());

    // One clip ("act"): 2 frames at 1 fps (0s -> 1s), bending lower 120 deg
    // about X and twisting hand 90 deg about Y.
    let clip_id = ClipId::from_name("act");
    let q_bend = Quat::angle_axis(2.094_395_2, Vec3::new(1.0, 0.0, 0.0));
    let q_twist = Quat::angle_axis(1.570_796_4, Vec3::new(0.0, 1.0, 0.0));
    let mut anim = Buf::<512>::new();
    anim.u32(1);
    anim.u32(clip_id.0);
    anim.f32(1.0);
    anim.u32(2);
    anim.u32(0); // non-looping so t = 1.0 lands on frame 1
    // Frame 0: rest
    for t in &rest_t {
        anim.f32s(t);
        anim.f32s(&[0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0]);
    }
    // Frame 1: lower bent, hand twisted
    for (i, t) in rest_t.iter().enumerate() {
        anim.f32s(t);
        let q = match i {
            1 => q_bend,
            2 => q_twist,
            _ => Quat::IDENTITY,
        };
        anim.f32s(&[q.x, q.y, q.z, q.w, 1.0, 1.0, 1.0]);
    }
    tmdl.section(b"ANIM", anim.slice());

    // HLPR: 2 rules — twist on 3 from 2 (Y, 0.5) and bend on 4 from 1 (offset + scale).
    let mut hlpr = Buf::<128>::new();
    hlpr.u32(2);
    hlpr.push(&[KIND_TWIST, 3, 2, TwistAxis::Y as u8]);
    hlpr.f32(0.5);
    hlpr.push(&[KIND_BEND, 4, 1, BEND_FLAG_SCALE, 3, 2]);
    // pos table: 0 deg -> 0, 90 deg -> (0, -0.008, 0.004), 150 deg -> (0, -0.016, 0.009)
    hlpr.f32s(&[0.0, 0.0, 0.0, 0.0]);
    hlpr.f32s(&[1.570_796_4, 0.0, -0.008, 0.004]);
    hlpr.f32s(&[2.617_993_8, 0.0, -0.016, 0.009]);
    // scale table: 0 deg -> 1, 150 deg -> (1.1, 1.0, 1.15)
    hlpr.f32s(&[0.0, 1.0, 1.0, 1.0]);
    hlpr.f32s(&[2.617_993_8, 1.1, 1.0, 1.15]);
    tmdl.section(b"HLPR", hlpr.slice());

    let mesh = Mesh::from_tmdl(tmdl.slice()).map_err(|_| "helpers: bad in-memory TMDL")?;
    if mesh.helper_count() != 2 {
        return Err("helpers: expected 2 HLPR rules");
    }
    let mut with_h = [Mat34::IDENTITY; 5];
    let mut without_h = [Mat34::IDENTITY; 5];
    let mut h = trino_core::StateHasher::new();
    let mut bad = false;
    for t in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
        let a = Some(AnimRef::new(clip_id, t));
        let n = mesh.pose_world(a, &mut with_h);
        if n != 5 {
            return Err("helpers: wrong joint count");
        }
        fold_mats(&mut h, &mut bad, &with_h);
    }
    mesh.without_helpers()
        .pose_world(Some(AnimRef::new(clip_id, 1.0)), &mut without_h);
    if with_h[3] == without_h[3] || with_h[4] == without_h[4] {
        return Err("helpers: twist/bend rules did not move their helper joints");
    }
    if bad {
        return Err("helpers: non-portable float in helper matrices");
    }
    Ok(h.value())
}

/// Deterministic spring-chain sweep (4-joint chain + sphere + capsule + stall
/// + teleport, issue #399).
#[cfg(any(not(target_os = "none"), feature = "springs-check"))]
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn springs_sweep() -> Result<u64, &'static str> {
    use trino_core::anim::springs::{COLLIDER_CAPSULE, COLLIDER_SPHERE, NO_JOINT, SPRG_VERSION};
    use trino_core::anim::{SpringRig, Springs};
    use trino_core::{Mat34, Quat, Vec3};

    let mut body = Buf::<256>::new();
    // v1, 5 joints, 2 colliders, 1 chain
    body.push(&[SPRG_VERSION, 5, 2, 1, NO_JOINT, 0, 1, 2, 3]);
    // Collider 0: sphere on joint 0
    body.push(&[COLLIDER_SPHERE, 0, NO_JOINT, 0]);
    body.f32s(&[0.09, 0.0, -0.25, 0.12, 0.0, 0.0, 0.0]);
    // Collider 1: capsule on joint 0
    body.push(&[COLLIDER_CAPSULE, 0, 0, 0]);
    body.f32s(&[0.07, 0.0, -0.05, -0.10, 0.0, -0.55, -0.10]);
    // Chain 0: 4 joints [1, 2, 3, 4], mask 0b11
    body.push(&[4, 0, 0, 0]);
    body.u32(0b11);
    body.f32s(&[0.6, 0.3, 0.4, 0.02]);
    body.push(&[1, 2, 3, 4]);
    for _ in 0..4 {
        body.f32s(&[0.0, -1.0, 0.0, 0.15]);
    }

    let rig = SpringRig::parse(body.slice(), 5).ok_or("springs: bad in-memory SPRG")?;
    let pose = [
        Mat34::from_trs(Vec3::new(0.0, 1.5, 0.0), Quat::IDENTITY, Vec3::ONE),
        Mat34::from_trs(Vec3::new(0.0, 1.5, 0.0), Quat::IDENTITY, Vec3::ONE),
        Mat34::from_trs(Vec3::new(0.0, 1.35, 0.0), Quat::IDENTITY, Vec3::ONE),
        Mat34::from_trs(Vec3::new(0.0, 1.20, 0.0), Quat::IDENTITY, Vec3::ONE),
        Mat34::from_trs(Vec3::new(0.0, 1.05, 0.0), Quat::IDENTITY, Vec3::ONE),
    ];

    let mut springs = Springs::<4>::new();
    let wind = Vec3::new(0.4, 0.0, -0.6);
    let mut h = trino_core::StateHasher::new();
    let mut bad = false;
    let mut swung = false;

    for frame in 0..45u32 {
        let t = frame as f32 * (1.0 / 60.0);
        let world = if frame >= 30 {
            // Teleport 100 m away at frame 30.
            Mat34::from_trs(Vec3::new(100.0, 0.0, t * 2.0), Quat::IDENTITY, Vec3::ONE)
        } else {
            let x = trino_core::math3d::sin(t * 4.0) * 0.35;
            let z = t * 3.5;
            let yaw = trino_core::math3d::cos(t * 3.0) * 0.5;
            Mat34::from_trs(
                Vec3::new(x, 0.0, z),
                Quat::angle_axis(yaw, Vec3::new(0.0, 1.0, 0.0)),
                Vec3::ONE,
            )
        };
        let dt = if frame == 35 { 0.5 } else { 1.0 / 60.0 };
        let mut joints = pose;
        springs.update(&rig, &mut joints, &world, wind, dt);
        if frame == 29 {
            let dx = joints[4].m[0][3] - pose[4].m[0][3];
            let dz = joints[4].m[2][3] - pose[4].m[2][3];
            swung = dx * dx + dz * dz > 0.002;
        }
        if matches!(frame, 0 | 10 | 20 | 29 | 30 | 35 | 44) {
            fold_mats(&mut h, &mut bad, &joints);
        }
    }
    if !swung {
        return Err("springs: chain did not swing during walk");
    }
    if bad {
        return Err("springs: non-portable float in spring matrices");
    }
    Ok(h.value())
}

/// The `helpers and springs` step (issues #396, #399, ADR 0114): checks the
/// pinned bit-exact hashes of the helper-joint and spring-chain sweeps and
/// verifies `Caps::max_spring_chains` on the active renderer.
#[cfg(any(not(target_os = "none"), feature = "springs-check"))]
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn helpers_and_springs(renderer: &dyn Renderer) -> Result<HelpersSpringsReport, &'static str> {
    #[cfg(not(target_os = "none"))]
    let helpers = {
        let h = helpers_sweep()?;
        if h != HELPERS_HASH {
            return Err("helpers and springs: helper poses differ from HELPERS_HASH");
        }
        h
    };
    #[cfg(target_os = "none")]
    let helpers = 0u64;

    let springs = springs_sweep()?;
    if springs != SPRINGS_HASH {
        return Err("helpers and springs: spring poses differ from SPRINGS_HASH");
    }
    let max_chains = renderer.caps().max_spring_chains;
    #[cfg(target_os = "none")]
    if max_chains != 0 {
        return Err("helpers and springs: N64 must report 0 max_spring_chains");
    }
    Ok(HelpersSpringsReport {
        helpers,
        springs,
        max_chains,
    })
}

/// `TRINO_STEP:helpers and springs helpers=... springs=... chains=...`.
#[cfg(any(not(target_os = "none"), feature = "springs-check"))]
pub fn log_helpers_and_springs(platform: &dyn Platform, r: &HelpersSpringsReport) {
    let mut line = TextBuf::<128>::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "TRINO_STEP:helpers and springs helpers={:#018x} springs={:#018x} chains={}\n",
            r.helpers, r.springs, r.max_chains
        ),
    );
    platform.log(line.as_str());
}

#[cfg(test)]
mod helpers_springs_tests {
    use super::*;

    #[test]
    fn the_helpers_and_springs_sweep_reproduces_its_pinned_values() {
        let h = helpers_sweep().expect("helpers sweep");
        let s = springs_sweep().expect("springs sweep");
        println!("HELPERS_HASH={h:#018x} SPRINGS_HASH={s:#018x}");
        assert_eq!(h, HELPERS_HASH, "found HELPERS_HASH={h:#018x}");
        assert_eq!(s, SPRINGS_HASH, "found SPRINGS_HASH={s:#018x}");
    }
}

// ------------------------------------------------------------------ faces --

/// What the `faces` self-test step (issue #397) verified.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FacesReport {
    pub tier: trino_core::FaceTier,
    pub blink_ok: bool,
    pub event_ok: bool,
}

const FACE_E_NEUTRAL: SpriteId = SpriteId::from_path("sprites/st_e_neutral");
const FACE_E_BLINK: SpriteId = SpriteId::from_path("sprites/st_e_blink");
const FACE_E_JOY: SpriteId = SpriteId::from_path("sprites/st_e_joy");
const FACE_M_NEUTRAL: SpriteId = SpriteId::from_path("sprites/st_m_neutral");
const FACE_M_A: SpriteId = SpriteId::from_path("sprites/st_m_a");

/// A tiny baked `TFAC` blob in `.rodata` (3 eye cells, 2 mouth cells, 1 event):
/// 200 bytes, zero heap, exercises `FaceRig::parse`, `Face` fades/vowels/blinks/
/// clip events, `Caps::face_tier` and `Renderer::pose_face` on every target.
const FACES_BLOB: [u8; 200] = {
    use trino_core::anim::face::{HAS_CELLS, MAGIC, VERSION};
    use trino_core::{EventId, Expr, ExprId, Vowel};
    const fn put_u16(b: &mut [u8; 200], at: usize, v: u16) {
        let le = v.to_le_bytes();
        b[at] = le[0];
        b[at + 1] = le[1];
    }
    const fn put_u32(b: &mut [u8; 200], at: usize, v: u32) {
        let le = v.to_le_bytes();
        b[at] = le[0];
        b[at + 1] = le[1];
        b[at + 2] = le[2];
        b[at + 3] = le[3];
    }
    const fn put_f32(b: &mut [u8; 200], at: usize, v: f32) {
        put_u32(b, at, v.to_bits());
    }
    let mut b = [0u8; 200];
    b[0] = MAGIC[0];
    b[1] = MAGIC[1];
    b[2] = MAGIC[2];
    b[3] = MAGIC[3];
    put_u16(&mut b, 4, VERSION);
    put_u16(&mut b, 6, HAS_CELLS);
    put_u32(&mut b, 8, ModelId::from_path("models/hero").0);
    // distance, blink(2..6), close, open, glance(0.8..3), glance_rad, yaw, pitch, lids
    let floats: [f32; 11] = [14.0, 2.0, 6.0, 0.07, 0.11, 0.8, 3.0, 0.05, 0.48, 0.35, 0.35];
    let mut i = 0;
    while i < 11 {
        put_f32(&mut b, 12 + i * 4, floats[i]);
        i += 1;
    }
    // identity head_inverse (offsets 56..104)
    put_f32(&mut b, 56, 1.0);
    put_f32(&mut b, 76, 1.0);
    put_f32(&mut b, 96, 1.0);
    // counts: joint_count=0, face_joints=0, exprs=0, entries=0, eyes=3, mouth=2, events=1, head=0
    put_u16(&mut b, 136, 3);
    put_u16(&mut b, 138, 2);
    put_u16(&mut b, 140, 1);
    // eyes (offset 144, 3 * 8 = 24 bytes)
    put_u32(&mut b, 144, ExprId::from_name("neutral").0);
    put_u32(&mut b, 148, FACE_E_NEUTRAL.0);
    put_u32(&mut b, 152, ExprId::from_name("blink").0);
    put_u32(&mut b, 156, FACE_E_BLINK.0);
    put_u32(&mut b, 160, Expr::JOY.0);
    put_u32(&mut b, 164, FACE_E_JOY.0);
    // mouth (offset 168, 2 * 8 = 16 bytes)
    put_u32(&mut b, 168, ExprId::from_name("neutral").0);
    put_u32(&mut b, 172, FACE_M_NEUTRAL.0);
    put_u32(&mut b, 176, Vowel::A.expr().0);
    put_u32(&mut b, 180, FACE_M_A.0);
    // events (offset 184, 16 bytes): face:joy:0.8:0.2
    put_u32(&mut b, 184, EventId::from_name("face:joy:0.8:0.2").0);
    put_u32(&mut b, 188, Expr::JOY.0);
    put_f32(&mut b, 192, 0.8);
    put_f32(&mut b, 196, 0.2);
    b
};

/// The `faces` self-test step (issue #397): parses a `TFAC` blob, drives a
/// [`trino_core::Face`] with a clip event, vowel and blink, verifies the
/// chosen cells and `Caps::face_tier`, and checks `Renderer::pose_face` on
/// every target.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn faces(renderer: &mut dyn Renderer) -> Result<FacesReport, &'static str> {
    use trino_core::{EventId, Expr, Face, FaceRig, FaceTier, Mat34, Vowel};
    let rig = FaceRig::parse(&FACES_BLOB).map_err(|_| "faces: TFAC parse failed")?;
    let mut face = Face::new(7);
    face.life(false);
    if face.cell_eyes(&rig) != Some(FACE_E_NEUTRAL) || face.cell_mouth(&rig) != Some(FACE_M_NEUTRAL)
    {
        return Err("faces: neutral cells mismatch");
    }
    let event_ok = face.clip_event(&rig, EventId::from_name("face:joy:0.8:0.2"));
    if !event_ok {
        return Err("faces: clip event not found");
    }
    face.update(&rig, &Mat34::IDENTITY, 0.25);
    if face.cell_eyes(&rig) != Some(FACE_E_JOY) {
        return Err("faces: joy eye cell not chosen after clip event");
    }
    face.speak(Vowel::A, 0.9);
    if face.cell_mouth(&rig) != Some(FACE_M_A) {
        return Err("faces: vowel A mouth cell not chosen");
    }
    face.set(Expr::BLINK_L, 1.0);
    face.set(Expr::BLINK_R, 1.0);
    let blink_ok = face.cell_eyes(&rig) == Some(FACE_E_BLINK);
    if !blink_ok {
        return Err("faces: blink did not override joy cell");
    }
    let tier = renderer.caps().face_tier;
    let want_tier = match renderer.caps().family {
        trino_core::Family::Pc | trino_core::Family::Web => FaceTier::Joints,
        trino_core::Family::N64 | trino_core::Family::N3ds => FaceTier::Cells,
    };
    if tier != want_tier {
        return Err("faces: Caps::face_tier does not match platform family");
    }
    // Unloaded model / cells tier: pose_face keeps the given anim (None).
    if renderer
        .pose_face(ModelId(0), None, &Mat34::IDENTITY, &rig, &face)
        .is_some()
    {
        return Err("faces: pose_face pushed a pose for an unloaded model");
    }
    Ok(FacesReport {
        tier,
        blink_ok,
        event_ok,
    })
}

/// `TRINO_STEP:faces tier=... ok`.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn log_faces(platform: &dyn Platform, r: &FacesReport) {
    let tier = match r.tier {
        trino_core::FaceTier::Joints => "joints",
        trino_core::FaceTier::Cells => "cells",
    };
    let mut line = TextBuf::<64>::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "TRINO_STEP:faces tier={} blink={} event={} ok\n",
            tier, r.blink_ok as u8, r.event_ok as u8
        ),
    );
    platform.log(line.as_str());
}
