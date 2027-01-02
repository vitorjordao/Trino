//! The browser self-test (`?selftest`): the consoles' self-test
//! (`apps/3ds`, `apps/n64`) on the Web backend, step for step, spread over
//! animation frames so the page stays live and the harness can watch.
//!
//! 1. `castle64::selftest::engine_checks` (text, blobs, a save to
//!    `localStorage`, textured 3D, texture formats, billboards, occlusion,
//!    two screens, skinning, palettes, instancing, local lights, AO, water,
//!    impostors, particles, portals), then audio and idle input. The
//!    probes read pixels back where the browser can wait for the GPU;
//!    where it can't (every browser tried, WebGL2 too) they report
//!    themselves skipped (`TRINO_STEP:… skipped`), and the golden frames
//!    below hold the picture instead.
//!    Then `quality bench` (#55): the quality calibration as a page runs
//!    it on `?quality=auto`, one presented frame per animation frame timed
//!    by the intervals, done in 3 s with the renderer as it was. Then
//!    `audio codecs` (#53, `castle64::selftest::AudioCodecs`, a step
//!    per frame): Vorbis and PCM sounds play and end, a streamed track
//!    delivers samples with no underruns, a duck rule ramps. It needs the
//!    audio context running, so it waits for a gesture (the harness clicks
//!    the page); a context that never runs fails the step, and a browser
//!    without Web Audio skips it, saying so. Before it, `asset groups`
//!    (#56): the level groups' bundles download beside the pack while
//!    frames go on, `castle64::selftest::asset_groups` loads, draws and
//!    unloads them as on the consoles, then a soak of load/unload cycles
//!    runs over animation frames with the heap back at its baseline after
//!    (WebGL2 frees GPU objects only once the page's event loop turns).
//!    `host services web` (#200) proves a good address with no gesture is
//!    refused by `Platform::open_url`; after `audio codecs`, `open url` waits for a
//!    new click (the harness's), opens one tab on it and proves a second request in
//!    the same frame is refused. The harness counts the tabs.
//! 2. The showcase demo plays every coin to the goal through the river, and
//!    the same level baked as data plays through too.
//! 3. castle64: gravity, a walk, a jump and the bot's whole Green Hills run
//!    to its star.
//! 4. Solid Eleven's scripted match (its own asset pack): the sim hash must
//!    equal the PC's and the consoles' (`solid_eleven::selftest`).
//! 5. Golden frames read back at 640×480 — the showcase river, the
//!    castle64 hub, a scene's lamps (ADR 0088) — handed to the harness (`trino_frame`), which compares
//!    them with `tests/golden/web/`. A read back of the `draw 2d` frame is
//!    probed here, so the scissor and the triangles are checked in a
//!    browser; so are the `liquid` frame, against the core, the `any
//!    scale`, `draw order`, `draw modes`, `level fade` and `runtime textures` frames' and
//!    the `linear blend` frame's, without a post stack and under one, and the
//!    three `lamp shadow` frames, against the core, and the `cascades` frame (a
//!    shadow near and one far, drawn over kept maps). The `linear sky` frame is
//!    both: probed against the core and a golden. The `density view` frame
//!    (ADR 0119) is a debug view drawn in the browser, probed against
//!    `trino_core::texel_density`.
//!
//! `TRINO_TEST_PASS` or `TRINO_TEST_FAIL:<why>` ends the run.

use trino_core::{Button, Color, Game, InputState, Platform, Renderer, Vec2};
use trino_platform_web::js;
use trino_platform_web::{Flow, WebHost, run};
use trino_render_wgpu::PendingRead;

const DT: f32 = 1.0 / 60.0;
/// The read back that is probed here, not compared with a golden.
const DRAW_2D: &str = "draw 2d";
/// Probed here too: the stylized liquids (ADR 0073).
const LIQUID: &str = "liquid";
/// And stylized toon shading (ADR 0115): base light and linear light within 2/255.
const TOON: [&str; castle64::selftest::TOON_FRAMES.len()] = ["toon", "toon linear"];
/// And the stretched and mirrored sheets (ADR 0081).
const ANY_SCALE: &str = "any scale";
/// And the far veil over near ink (ADR 0082).
const DRAW_ORDER: &str = "draw order";
/// And the cutoff, the back faces and the multiply blend (ADR 0085).
const DRAW_MODES: &str = "draw modes";
/// And two levels of detail sharing the pixels out (ADR 0132).
const LEVEL_FADE: &str = "level fade";
/// The `kept meshes` probes: a mesh at rest, then its new version.
const KEPT_MESHES: [&str; 2] = ["kept mesh at rest", "kept mesh changed"];
/// And three pictures of one texture, a frame each (ADR 0086).
const RUNTIME_TEXTURES: [&str; 3] = [
    "runtime textures",
    "runtime textures, rewritten",
    "runtime textures, resized",
];
/// Probed here too: the numbers worked out by hand (ADR 0068), then the same
/// frame through the post stack, whose scene holds linear light in 64 bits a
/// pixel and in 32 (ADR 0090).
const LINEAR_BLEND: [&str; castle64::selftest::LINEAR_BLEND_FRAMES.len()] = [
    "linear blend",
    "linear blend under post",
    "linear blend under post, 32 bits",
];
/// Planar shadows over a scene without an alpha (ADR 0090).
const PLANAR_ONCE: &str = "planar shadows, 32 bits";
/// And a sky mirrored by table, an ambient's horizon, a cone and a pane in
/// the shadow (ADR 0089): a golden too.
const LINEAR_SKY: &str = "linear sky";
/// And cards with normal and packed maps (ADR 0121): a golden too.
const SURFACE_MAPS: &str = "surface maps";
const SURFACE_PALETTE: &str = "surface palette";
/// And cards read by their height (ADR 0122): a golden too.
const PARALLAX: &str = "parallax";
/// Probed here: the same cards, the marched one from a mesh whose
/// `relief_edges` strip takes all of the march (`RLFW`).
const PARALLAX_SHARE: &str = "parallax share";
/// Probed here: a mark over the marched card, marching with it (ADR 0129 §8).
const PARALLAX_MARK: &str = "parallax mark";
/// And one debug view (ADR 0119), `density`: its shader reads the bound
/// texture's size and the screen's derivatives.
const DENSITY_VIEW: &str = "density view";
/// A marked lamp's shadow (ADR 0084): blocked, at a strength of 0.6 with
/// the map kept, and let go with the map drawn again.
const LAMP_SHADOWS: [&str; castle64::selftest::LAMP_SHADOW_FRAMES.len()] =
    ["lamp shadow", "lamp shadow kept", "lamp shadow drawn again"];
/// The sun's cascades over far maps kept in the atlas (ADR 0135).
const CASCADES: &str = "cascades";
/// The same under the linear tier (the main page: its pipelines are built by
/// the frame itself).
const CASCADES_LINEAR: &str = "cascades linear";
/// The golden frames' size (the Web profile's starting picture).
pub const GOLDEN: (u32, u32) = (640, 480);
/// Simulation time per animation frame for the long stages (ms).
const BUDGET_MS: u64 = 40;

/// Where the run is.
enum Stage {
    Engine,
    Bench(Box<BenchRun>),
    /// `asset groups`: a bundle that isn't there fails its group, and the
    /// next load asks again (issue #236).
    GroupRetry(GroupRetry),
    /// `asset groups`: frames spent waiting for the bundles' downloads.
    Groups(u32),
    GroupSoak(Box<GroupSoak>),
    Audio(Box<AudioRun>),
    /// A stereo track's graph rendered offline by the browser (ADR 0074), and
    /// when it began.
    Stereo(trino_platform_web::StereoCheck, u64),
    /// `open url`'s second half: a tab opens on a new gesture. Holds when
    /// the stage began waiting (page clock, µs).
    OpenUrl(Option<u64>),
    Demos,
    Castle(Box<CastleRun>),
    LoadFootball,
    Football(Box<solid_eleven::SolidElevenGame>, u32),
    /// The linear blend's and the lamps' pipelines, built ahead (issue #307)
    /// for each of `LINEAR_BLEND_FRAMES`' scenes: how many were asked for.
    BlendWarm(usize),
    /// The demo story's panels' groups, downloaded again for its golden (the
    /// bundles were let go with the soak): frames waited.
    StoryWarm(u32),
    Golden(Vec<(&'static str, Option<PendingRead>)>),
    Done,
}

/// The density view's target in this step, px/m.
const DENSITY: f32 = 40.0;
/// Its two quads: how far from the middle, and how many times the 64-texel
/// picture repeats over their 1.6 m.
const DENSITY_QUADS: [(f32, f32); 2] = [(-1.1, 1.0), (1.1, 8.0)];
const DENSITY_EYE: f32 = 3.0;
const DENSITY_FOV: f32 = 60.0;

/// Two quads facing the camera, one on target and one far over it, drawn in
/// the density view. `false` where the adapter can't draw a view.
fn density_view_frame(r: &mut trino_render_wgpu::PcRenderer) -> Result<bool, String> {
    use trino_core::debug_view::DebugView;
    use trino_core::render3d::Camera3;
    use trino_core::{DynVertex, DynamicMesh, Mat34, ModelParams, SpriteId, TextureImage, Vec3};
    let picture = SpriteId::from_path("selftest/density");
    let rgba = [200; 64 * 64 * 4];
    let image = TextureImage {
        width: 64,
        height: 64,
        rgba: &rgba,
    };
    Renderer::write_texture(r, picture, &image, 1)
        .map_err(|e| format!("density view: a texture was refused: {e:?}"))?;
    if !r.set_debug_view(DebugView::Density) {
        return Ok(false);
    }
    r.set_debug_view_density(DENSITY, 0.25);
    r.begin_frame(Color::rgb(20, 24, 32));
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 0.0, -DENSITY_EYE),
        target: Vec3::ZERO,
        fov_y: DENSITY_FOV.to_radians(),
        ..Camera3::DEFAULT
    });
    for (x, repeats) in DENSITY_QUADS {
        let corner = |dx: f32, dy: f32, u: f32, v: f32| DynVertex {
            uv: Vec2::new(u * repeats, v * repeats),
            ..DynVertex::new(
                Vec3::new(x + dx, dy, 0.0),
                Vec3::new(0.0, 0.0, -1.0),
                Color::WHITE,
            )
        };
        let vertices = [
            corner(-0.8, -0.8, 0.0, 1.0),
            corner(-0.8, 0.8, 0.0, 0.0),
            corner(0.8, 0.8, 1.0, 0.0),
            corner(0.8, -0.8, 1.0, 1.0),
        ];
        let mesh = DynamicMesh::new(&vertices, &[0, 1, 2, 0, 2, 3]).textured(picture);
        let params = ModelParams {
            double_sided: true,
            ..ModelParams::DEFAULT
        };
        r.draw_mesh(&mesh, &Mat34::IDENTITY, &params);
    }
    r.end_frame();
    r.set_debug_view(DebugView::Off);
    Ok(true)
}

/// Each quad's middle is the color the core gives its texels per meter.
fn check_density_view(
    (w, h): (u32, u32),
    pixel: impl Fn(u32, u32) -> Option<Color>,
) -> Result<bool, &'static str> {
    let half = (DENSITY_FOV * 0.5).to_radians().tan() * DENSITY_EYE;
    for (x, repeats) in DENSITY_QUADS {
        // (The world is left-handed: from -Z, +X is on the right.)
        let column = (w as f32 * 0.5 + x / half * h as f32 * 0.5) as u32;
        let Some(got) = pixel(column, h / 2) else {
            return Ok(false);
        };
        let px_per_m = 64.0 * repeats / 1.6;
        let want = trino_core::texel_density::view_color(px_per_m, DENSITY, 0.25);
        let off = got.r.abs_diff(want.r);
        let off = off.max(got.g.abs_diff(want.g)).max(got.b.abs_diff(want.b));
        if off > 3 {
            js::log(&format!(
                "density view: {px_per_m} px/m shows {got:?}, not {want:?}"
            ));
            return Err("density view: a quad's color is not its density's");
        }
    }
    Ok(true)
}

/// The frame just drawn found its pipelines built.
fn built_ahead(r: &trino_render_wgpu::PcRenderer, name: &str, failed: &mut Option<String>) {
    let built = r.frame_times().pipelines;
    if built != 0 {
        *failed = Some(format!("{name}: {built} pipelines after the precompile"));
    }
}

/// castle64's run, frame by frame.
struct CastleRun {
    game: castle64::Castle64Game,
    bot: castle64::bot::Bot,
    phase: u8,
    frames: u32,
    ground_y: f32,
    z0: f32,
    peak: f32,
}

/// Step `quality bench`, frame by frame.
struct BenchRun {
    bench: trino_render_wgpu::Bench,
    /// The page clock at the last bench frame (µs).
    last: Option<u64>,
    /// The renderer's render scale and MSAA before, which must come back.
    before: (f32, u32),
}

/// Steps `audio codecs` then `audio control`, frame by frame.
struct AudioRun {
    step: castle64::selftest::AudioCodecs,
    /// `audio control`, once the codecs passed.
    control: Option<castle64::selftest::AudioControl>,
    /// When it started waiting for the context to run (page clock, µs).
    waiting_since: Option<u64>,
    /// Frames in a row that came on time while waiting to start.
    smooth: u32,
    frames: u32,
    /// The page clock at the step's start and its last frame, and the
    /// longest gap between two of its frames (µs): what a failure reports.
    started: Option<u64>,
    last: u64,
    max_gap: u64,
}

impl AudioRun {
    fn new() -> Self {
        AudioRun {
            step: castle64::selftest::AudioCodecs::new(),
            control: None,
            waiting_since: None,
            smooth: 0,
            frames: 0,
            started: None,
            last: 0,
            max_gap: 0,
        }
    }
}

/// A load that fails, then one that must not: the pack's address, and
/// frames spent waiting.
struct GroupRetry {
    pack: String,
    failed: bool,
    frames: u32,
}

impl GroupRetry {
    /// Ask for `selftest_level` where the server has nothing.
    fn start(host: &mut WebHost) -> Result<GroupRetry, String> {
        let pack = host
            .set_groups_beside("assets/not-here.pak")
            .ok_or("asset groups: no pack to fetch them beside")?;
        // The consoles' check loads and unloads inside one task of the
        // browser, where no request is ever answered.
        host.keep_bundles(true);
        host.platform.load_group(castle64::selftest::LEVEL);
        Ok(GroupRetry {
            pack,
            failed: false,
            frames: 0,
        })
    }

    /// One frame; `Ok(true)` once the second load is ready.
    fn frame(&mut self, host: &mut WebHost) -> Result<bool, String> {
        use trino_core::LoadState;
        let level = castle64::selftest::LEVEL;
        host.pump_groups();
        self.frames += 1;
        match (host.platform.group_state(level), self.failed) {
            (LoadState::Failed, false) => {
                self.failed = true;
                host.set_groups_beside(&self.pack);
                host.platform.unload_group(level);
                host.platform.load_group(level);
            }
            (LoadState::Ready, true) => return Ok(true),
            (LoadState::Ready, false) => {
                return Err("asset groups: a bundle that isn't there loaded".into());
            }
            (LoadState::Failed, true) => {
                return Err("asset groups: a failed group did not load again".into());
            }
            _ if self.frames > GROUP_WAIT_FRAMES => {
                return Err(format!(
                    "asset groups: no answer after {} frames (failed once: {})",
                    self.frames, self.failed
                ));
            }
            _ => {}
        }
        Ok(false)
    }
}

/// Frames `asset groups` waits for its two bundles to download and decode.
const GROUP_WAIT_FRAMES: u32 = 600;

/// The page's backends and loader for `castle64::selftest::asset_groups`.
struct GroupHost<'a>(&'a mut WebHost);

impl castle64::selftest::GroupHost for GroupHost<'_> {
    fn parts(&mut self) -> (&mut dyn trino_core::Renderer, &mut dyn Platform) {
        (&mut self.0.renderer, &mut self.0.platform)
    }

    fn pump(&mut self) {
        self.0.pump_groups();
    }

    /// The `entity layout` step's cells: a heap block per cell, freed
    /// before the next; refused when the heap has no such block.
    fn with_scratch(
        &mut self,
        bytes: usize,
        f: &mut castle64::entity_layout::ScratchFn<'_>,
    ) -> bool {
        let mut v: Vec<core::mem::MaybeUninit<u8>> = Vec::new();
        if v.try_reserve_exact(bytes).is_err() {
            return false;
        }
        // SAFETY: `MaybeUninit` needs no initialization.
        unsafe { v.set_len(bytes) };
        f(&mut v, &mut self.0.platform);
        true
    }

    /// No heap check here: inside one animation frame WebGL2 can't free
    /// the GPU objects an unload dropped (wgpu waits on GL fences, which
    /// signal once the event loop turns). [`soak_frame`] checks the heap
    /// over real frames instead.
    fn heap_tolerance(&self) -> u32 {
        u32::MAX
    }

    /// The GPU T&L path against the CPU's (issue #112's parity check).
    fn set_hardware_tnl(&mut self, on: bool) -> bool {
        self.0.renderer.set_hw_tnl(on);
        true
    }
}

/// Frames the soak loads and unloads `selftest_level` for, and the frames
/// it lets go by before reading the heap on either side.
const SOAK_FRAMES: u32 = 240;
const SETTLE_FRAMES: u32 = 20;
/// How far the heap may end above its baseline: wgpu's trackers grow a
/// little over frames, as on the PC.
const SOAK_TOLERANCE: u32 = 64 * 1024;

/// The `asset groups` soak over animation frames.
#[derive(Default)]
struct GroupSoak {
    frames: u32,
    cycles: u32,
    /// The heap after the first settle (none yet: settling).
    baseline: Option<u32>,
    /// The soak's frames are through: the last settle runs.
    soaked: bool,
    settle: u32,
}

/// One frame of the soak: settle, load/unload `selftest_level` for
/// [`SOAK_FRAMES`], settle, then the heap must be back (`Ok(true)`).
fn soak_frame(s: &mut GroupSoak, host: &mut WebHost) -> Result<bool, String> {
    use castle64::selftest::LEVEL;
    use trino_core::LoadState;
    host.pump_groups();
    let settling = s.baseline.is_none() || s.soaked;
    if settling {
        host.platform.unload_group(LEVEL);
        s.settle += 1;
        // (A warm-up still handing over pipelines grows the heap once: the
        // earlier checks' passes, filled behind them.)
        if s.settle >= SETTLE_FRAMES
            && host.platform.group_state(LEVEL) == LoadState::Unloaded
            && host.renderer.precompile_status().is_done()
        {
            let heap = host.platform.memory().heap_used;
            s.settle = 0;
            match s.baseline {
                None => s.baseline = Some(heap),
                Some(base) => {
                    let drift = heap.saturating_sub(base);
                    js::log(&format!(
                        "TRINO_STEP:asset groups soak frames={} cycles={} heap_baseline={base} \
                         heap_drift={drift}",
                        s.frames, s.cycles
                    ));
                    if drift > SOAK_TOLERANCE {
                        return Err(format!(
                            "asset groups: the heap ended {drift} bytes above its baseline \
                             after {} load/unload cycles",
                            s.cycles
                        ));
                    }
                    return Ok(true);
                }
            }
        }
    } else {
        match host.platform.load_group(LEVEL) {
            LoadState::Ready => {
                host.platform.unload_group(LEVEL);
                s.cycles += 1;
            }
            LoadState::Failed => return Err("asset groups: a group failed during the soak".into()),
            _ => {}
        }
        s.frames += 1;
        s.soaked = s.frames >= SOAK_FRAMES;
    }
    // A loading screen's frame.
    let r = &mut host.renderer;
    let caps = *trino_core::Renderer::caps(r);
    let (w, h) = (caps.screen_width as f32, caps.screen_height as f32);
    trino_core::Renderer::begin_frame(r, trino_core::Color::BLACK);
    let done = w * 0.6 * (s.frames as f32 / SOAK_FRAMES as f32).min(1.0);
    trino_core::Renderer::fill_rect(
        r,
        trino_core::Rect::new(w * 0.2, h * 0.5, done, 8.0),
        trino_core::Color::rgb(80, 220, 120),
    );
    trino_core::Renderer::end_frame(r);
    Ok(false)
}

/// The demo story's asset groups, one per panel, then the one it plays over
/// (issue #380). The step runs inside one task of the browser, where no
/// request is answered: all four are downloaded before it.
fn story_groups() -> [trino_core::GroupId; 4] {
    ["story_p1", "story_p2", "story_p3", "story_behind"].map(trino_core::GroupId::from_name)
}

/// Every group a step loads: castle64's, then the story's.
fn step_groups() -> impl Iterator<Item = trino_core::GroupId> {
    castle64::selftest::STEP_GROUPS
        .into_iter()
        .chain(story_groups())
}

/// One frame of `asset groups`: until the steps' groups downloaded and
/// decoded, pump; then unload them and run the consoles' check on the
/// downloaded bundles (`Ok(true)` once it passed).
fn groups_frame(host: &mut WebHost, frames: u32) -> Result<bool, String> {
    use trino_core::LoadState;
    host.pump_groups();
    let states: Vec<_> = step_groups()
        .map(|g| host.platform.group_state(g))
        .collect();
    if states.contains(&LoadState::Failed) {
        return Err("asset groups: a bundle failed to download or decode".into());
    }
    if states.iter().any(|s| *s != LoadState::Ready) {
        if frames > GROUP_WAIT_FRAMES {
            return Err(format!(
                "asset groups: the bundles were not in after {frames} frames ({states:?})"
            ));
        }
        return Ok(false);
    }
    js::log(&format!(
        "TRINO_STEP:asset groups downloaded in {frames} frames"
    ));
    // Downloaded: the steps load them from memory, like the consoles'
    // cartridge (the venue `physics cells` times, the door's room).
    for g in step_groups().filter(|g| *g != castle64::selftest::REPLAY_GROUP) {
        host.platform.unload_group(g);
    }
    host.pump_groups();
    let t0 = host.platform.now_micros();
    // The soak runs over animation frames next (`soak_frame`).
    let r = castle64::selftest::asset_groups(&mut GroupHost(host), 0)?;
    castle64::selftest::log_groups(&mut host.platform, &r);
    // The animation steps (issue #65) on the strider's downloaded bundle.
    castle64::selftest::anim_steps(&mut GroupHost(host))?;
    // The cross-platform replay (issue #67) on the recording's bundle.
    host.platform.log("TRINO_STEP:replay\n");
    let mut game = castle64::Castle64Game::new(host.screen());
    // What the browser fed and hashed goes back over the console as
    // `TRINO_REC:` lines: `test web` holds it to the PC's file.
    let mut rec = trino_core::replay::LineSink::new(|l: &str| js::log(l.trim_end()));
    let r = castle64::selftest::replay(&mut GroupHost(host), &mut game, false, Some(&mut rec))?;
    rec.end();
    castle64::selftest::log_replay(&host.platform, &r);
    // The demo story (issue #380) on its downloaded bundles.
    host.platform.log("TRINO_STEP:story\n");
    castle64::story_check::run(&mut GroupHost(host))?;
    js::log(&format!(
        "TRINO_STEP:asset groups took {}ms",
        (host.platform.now_micros() - t0) / 1000
    ));
    // The soak asks for its bundle each time, as a game's page does.
    host.keep_bundles(false);
    Ok(true)
}

/// How long `audio codecs` waits for the audio context to run (µs).
const AUDIO_WAIT_US: u64 = 30_000_000;
/// The step counts frames (a one-shot must outlive its first frames), so
/// it starts once frames come steadily: this many in a row, each within
/// [`SMOOTH_GAP_US`] of the last (the engine checks' GPU work drained).
const SMOOTH_FRAMES: u32 = 10;
const SMOOTH_GAP_US: u64 = 50_000;

/// A fetch in flight: its bytes (or error) once the browser has them.
type PackSlot = std::rc::Rc<std::cell::RefCell<Option<Result<Vec<u8>, String>>>>;

/// `?part=`: the WebGPU run takes two pages at once (`tools/web-test`), as
/// the linear light's pipelines compile in software there for minutes.
/// `main`: every step but the warm-up and the frames it must cover;
/// `linear`: only those (`BlendWarm`, then the linear blend's and the lamps'
/// frames). No `part`: all of it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    All,
    Main,
    Linear,
}

struct Run {
    part: Part,
    stage: Stage,
    failed: Option<String>,
    frame_no: u32,
    /// The football pack's load, started by `LoadFootball`.
    pack: Option<PackSlot>,
}

pub fn start(host: WebHost, part: &str) -> Result<(), String> {
    let part = match part {
        "" => Part::All,
        "main" => Part::Main,
        "linear" => Part::Linear,
        other => return Err(format!("unknown self-test part `{other}` (main, linear)")),
    };
    js::log("TRINO_STEP:web selftest start");
    let mut state = Run {
        part,
        stage: if part == Part::Linear {
            Stage::BlendWarm(0)
        } else {
            Stage::Engine
        },
        failed: None,
        frame_no: 0,
        pack: None,
    };
    run(host, move |host, _dt| state.step(host));
    Ok(())
}

impl Run {
    /// The story golden's bundles, downloaded again before the goldens.
    fn story_warm(&mut self, host: &mut WebHost) {
        for g in &story_groups()[..3] {
            host.platform.load_group(*g);
        }
        // (And the decals' corner: a frame of it is kept below.)
        host.platform.load_group(castle64::selftest::DECALS_GROUP);
        self.stage = Stage::StoryWarm(0);
    }

    fn fail(&mut self, why: String) {
        js::log(&format!("TRINO_TEST_FAIL:{why}"));
        self.failed = Some(why);
        self.stage = Stage::Done;
    }

    fn step(&mut self, host: &mut WebHost) -> Flow {
        // A click or key (the harness clicks the page) resumes the audio
        // context, as a game's first gesture does.
        if host.input.take_gesture() {
            host.audio.unlock();
        }
        host.publish_host_services();
        let started = host.platform.now_micros();
        let in_budget = |host: &WebHost| host.platform.now_micros() - started < BUDGET_MS * 1000;
        match &mut self.stage {
            Stage::Engine => {
                let r = &mut host.renderer;
                if let Err(e) = castle64::selftest::engine_checks(r, &mut host.platform) {
                    self.fail(format!("engine: {e}"));
                    return Flow::Continue;
                }
                // (Drawn once before the precompile, which builds what has
                // been seen: the golden stage reads it back.)
                host.renderer.upload_mesh(
                    castle64::parallax::MARK_MODEL,
                    castle64::parallax::mark_model(),
                );
                if let Err(e) = castle64::parallax::mark_frame(&mut host.renderer) {
                    self.fail(format!("engine: {e}"));
                    return Flow::Continue;
                }
                host.platform.log("TRINO_STEP:audio\n");
                if let Err(e) = castle64::selftest::audio_checks(&mut host.audio) {
                    self.fail(format!("audio: {e}"));
                    return Flow::Continue;
                }
                host.platform.log("TRINO_STEP:input\n");
                if let Err(e) = castle64::selftest::idle_input_checks(&mut host.input) {
                    self.fail(e.to_string());
                    return Flow::Continue;
                }
                host.platform.log("TRINO_STEP:players\n");
                match castle64::selftest::players_checks(&mut host.input) {
                    Ok(r) => castle64::selftest::log_players(&host.platform, &r),
                    Err(e) => {
                        self.fail(e.to_string());
                        return Flow::Continue;
                    }
                }
                // The consoles' lockstep (issue #117), in wasm.
                match castle64::selftest::lockstep_checks() {
                    Ok(r) => castle64::selftest::log_lockstep(&host.platform, &r),
                    Err(e) => {
                        self.fail(e.to_string());
                        return Flow::Continue;
                    }
                }
                host.platform.log("TRINO_STEP:host services web\n");
                if let Err(e) = host_services_refusals(host) {
                    self.fail(format!("host services: {e}"));
                    return Flow::Continue;
                }
                host.platform.log("TRINO_STEP:save capacity web\n");
                if let Err(e) = save_capacity_web(host) {
                    self.fail(format!("save capacity web: {e}"));
                    return Flow::Continue;
                }
                host.platform.log("TRINO_STEP:ktx2 transcode\n");
                if let Err(e) = ktx2_check(host) {
                    self.fail(format!("ktx2: {e}"));
                    return Flow::Continue;
                }
                host.platform.log("TRINO_STEP:asset groups\n");
                match GroupRetry::start(host) {
                    Ok(r) => self.stage = Stage::GroupRetry(r),
                    Err(e) => self.fail(e),
                }
            }
            Stage::GroupRetry(retry) => {
                match retry.frame(host) {
                    Ok(true) => {}
                    Ok(false) => return Flow::Continue,
                    Err(e) => {
                        self.fail(e);
                        return Flow::Continue;
                    }
                }
                js::log(&format!(
                    "TRINO_STEP:asset groups retried a failed download in {} frames",
                    retry.frames
                ));
                // The animation steps' strider too (they run at the end of
                // the consoles' check, on the downloaded bundles).
                for g in step_groups() {
                    host.platform.load_group(g);
                }
                self.stage = Stage::Groups(0);
            }
            Stage::Groups(frames) => {
                *frames += 1;
                match groups_frame(host, *frames) {
                    Ok(false) => {}
                    Ok(true) => self.stage = Stage::GroupSoak(Box::default()),
                    Err(e) => self.fail(e),
                }
            }
            Stage::GroupSoak(soak) => match soak_frame(soak, host) {
                Ok(false) => {}
                Ok(true) => {
                    host.platform.log("TRINO_STEP:quality bench\n");
                    let before = (host.renderer.render_scale(), host.renderer.msaa());
                    let bench = host.renderer.bench_begin(
                        &trino_core::PresetTable::BUILT_IN,
                        trino_platform_web::BENCH_TARGET_US,
                        trino_platform_web::BENCH_BUDGET,
                        true,
                    );
                    self.stage = Stage::Bench(Box::new(BenchRun {
                        bench,
                        last: None,
                        before,
                    }));
                }
                Err(e) => self.fail(e),
            },
            Stage::Bench(b) => {
                let now = host.platform.now_micros();
                let interval = b.last.map(|t| (now - t).min(u32::MAX as u64) as u32);
                b.last = Some(now);
                if let Some(cal) = host.renderer.bench_step(&mut b.bench, interval) {
                    js::log(&format!("TRINO_STEP:quality bench {}", cal.summary()));
                    let after = (host.renderer.render_scale(), host.renderer.msaa());
                    if cal.results.is_empty() || cal.elapsed.as_secs_f32() > 3.0 {
                        self.fail(format!("quality bench: {}", cal.summary()));
                    } else if after != b.before {
                        let before = b.before;
                        self.fail(format!(
                            "quality bench: the renderer came back at {after:?}, not {before:?}"
                        ));
                    } else {
                        host.platform.log("TRINO_STEP:audio codecs\n");
                        self.stage = Stage::Audio(Box::new(AudioRun::new()));
                    }
                }
            }
            Stage::Audio(a) => match audio_frame(a, host, started) {
                Ok(false) => {}
                Ok(true) if !host.audio.has_web_audio() => self.stage = Stage::OpenUrl(None),
                Ok(true) => {
                    host.platform.log("TRINO_STEP:stereo music\n");
                    let check = trino_platform_web::StereoCheck::start();
                    self.stage = Stage::Stereo(check, started);
                }
                Err(e) => self.fail(e),
            },
            Stage::Stereo(check, since) => match check.poll() {
                Some(Ok(())) => {
                    js::log("TRINO_STEP:stereo music ok");
                    self.stage = Stage::OpenUrl(None);
                }
                Some(Err(e)) => self.fail(format!("stereo music: {e}")),
                None if started - *since > AUDIO_WAIT_US => {
                    self.fail("stereo music: the offline render never ended".into());
                }
                None => {}
            },
            Stage::OpenUrl(since) => match open_url_frame(since, host, started) {
                Ok(false) => {}
                Ok(true) => self.stage = Stage::Demos,
                Err(e) => self.fail(e),
            },
            Stage::Demos => {
                host.platform.log("TRINO_STEP:showcase demo\n");
                let screen = Vec2::new(GOLDEN.0 as f32, GOLDEN.1 as f32);
                let mut demo = showcase::ShowcaseGame::with_screen(screen);
                let mut n = 0u32;
                let (renderer, audio) = (&mut host.renderer, &mut host.audio);
                let result = showcase::run_demo(&mut demo, |g, input| {
                    g.update(input, audio, DT);
                    if n.is_multiple_of(32) {
                        g.render(renderer);
                    }
                    n += 1;
                });
                if let Err(e) = result {
                    self.fail(format!("showcase: {e}"));
                    return Flow::Continue;
                }
                if demo.splashes == 0 {
                    self.fail("showcase: the demo never entered the river".into());
                    return Flow::Continue;
                }
                host.platform.log("TRINO_STEP:baked scene\n");
                let mut n = 0u32;
                let (renderer, audio) = (&mut host.renderer, &mut host.audio);
                let result = showcase::check_baked(&host.platform, |g, input| {
                    g.update(input, audio, DT);
                    if n.is_multiple_of(32) {
                        g.render(renderer);
                    }
                    n += 1;
                });
                if let Err(e) = result {
                    self.fail(format!("baked scene: {e}"));
                    return Flow::Continue;
                }
                host.platform.log("TRINO_STEP:castle64\n");
                let screen = host.screen();
                self.stage = Stage::Castle(Box::new(CastleRun {
                    game: castle64::Castle64Game::new(screen),
                    bot: castle64::bot::Bot::new(castle64::bot::GREEN_RUN),
                    phase: 0,
                    frames: 0,
                    ground_y: 0.0,
                    z0: 0.0,
                    peak: 0.0,
                }));
            }
            Stage::Castle(c) => {
                while in_budget(host) {
                    match castle_frame(c, host, &mut self.frame_no) {
                        Ok(false) => {}
                        Ok(true) => {
                            js::log(&format!(
                                "TRINO_STEP:castle64 bot reached the star in {} frames",
                                c.frames
                            ));
                            self.stage = Stage::LoadFootball;
                            break;
                        }
                        Err(e) => {
                            self.fail(e);
                            break;
                        }
                    }
                }
            }
            Stage::LoadFootball => {
                // Solid Eleven's own pack, fetched while frames go on.
                match &self.pack {
                    None => {
                        host.platform.log("TRINO_STEP:solid eleven pack\n");
                        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
                        let fill = slot.clone();
                        wasm_bindgen_futures::spawn_local(async move {
                            let r = trino_platform_web::fetch("assets/solid-eleven.pak").await;
                            *fill.borrow_mut() = Some(r);
                        });
                        self.pack = Some(slot);
                    }
                    Some(slot) => {
                        let Some(result) = slot.borrow_mut().take() else {
                            return Flow::Continue;
                        };
                        match result.and_then(|bytes| host.load_pack_bytes(&bytes)) {
                            Ok(_) => {
                                // The PC's two-player recording (issue #67)
                                // on a fresh game first.
                                host.platform.log("TRINO_STEP:solid eleven replay\n");
                                let mut r =
                                    Box::new(solid_eleven::SolidElevenGame::new(host.screen()));
                                if let Err(e) = solid_eleven::selftest::replay_two_players(
                                    &mut host.platform,
                                    &mut r,
                                ) {
                                    self.fail(format!("solid eleven: {e}"));
                                    return Flow::Continue;
                                }
                                host.platform.log("TRINO_STEP:solid eleven match\n");
                                let mut g =
                                    Box::new(solid_eleven::SolidElevenGame::new(host.screen()));
                                solid_eleven::selftest::begin(&mut g);
                                self.stage = Stage::Football(g, 0);
                            }
                            Err(e) => self.fail(format!("solid eleven pack: {e}")),
                        }
                    }
                }
            }
            Stage::Football(g, frame) => {
                while in_budget(host) && *frame < solid_eleven::selftest::FRAMES {
                    let input = solid_eleven::selftest::input(*frame);
                    g.update(&input, &mut host.audio, solid_eleven::selftest::DT);
                    if frame.is_multiple_of(10) {
                        g.render(&mut host.renderer);
                    }
                    *frame += 1;
                }
                if *frame >= solid_eleven::selftest::FRAMES {
                    js::log(&format!(
                        "TRINO_SE_HASH:{:#010x}",
                        solid_eleven::selftest::hash(g)
                    ));
                    match solid_eleven::selftest::check(g) {
                        Ok(()) if self.part == Part::Main => self.story_warm(host),
                        Ok(()) => self.stage = Stage::BlendWarm(0),
                        Err(e) => self.fail(format!("solid eleven: {e}")),
                    }
                }
            }
            Stage::BlendWarm(asked) => {
                use trino_core::{
                    LinearPasses, PrecompileRequest, ScenePrecision, lit::LinearBlend,
                };
                // One after the other: a request for a precision takes the
                // other one's passes off the queue.
                const SCENES: [ScenePrecision; 2] =
                    [ScenePrecision::Bits64, ScenePrecision::Bits32];
                if !host.renderer.precompile_status().is_done() {
                    // (A step is handed over after a frame, once the browser
                    // is through the last: a loading screen's frames.)
                    let r = &mut host.renderer;
                    trino_core::Renderer::begin_frame(r, trino_core::Color::BLACK);
                    trino_core::Renderer::end_frame(r);
                } else if let Some(&precision) = SCENES.get(*asked) {
                    let request = PrecompileRequest::EVERYTHING
                        .with_linear(LinearPasses::default().with_lamp_shadows())
                        .with_linear_blend(LinearBlend::ALL)
                        .with_precision(precision)
                        // (The linear page draws cascades before any step of
                        // the self-test has built their pipelines.)
                        .with_cascades();
                    let jobs = host.renderer.precompile(&request).total;
                    js::log(&format!(
                        "TRINO_STEP:linear blend precompile {precision:?} jobs={jobs}"
                    ));
                    *asked += 1;
                } else if self.part == Part::Linear {
                    self.stage = Stage::Golden(Vec::new());
                } else {
                    self.story_warm(host);
                }
            }
            Stage::StoryWarm(frames) => {
                *frames += 1;
                host.pump_groups();
                let states = story_groups().map(|g| host.platform.group_state(g));
                let corner = host.platform.group_state(castle64::selftest::DECALS_GROUP);
                let panels = &states[..3];
                if panels.contains(&trino_core::LoadState::Failed) || *frames > GROUP_WAIT_FRAMES {
                    self.fail(format!(
                        "story golden: its bundles did not come ({panels:?})"
                    ));
                } else if panels.iter().all(|s| *s == trino_core::LoadState::Ready)
                    && corner == trino_core::LoadState::Ready
                {
                    self.stage = Stage::Golden(Vec::new());
                }
            }
            Stage::Golden(reads) => {
                if reads.is_empty() {
                    host.platform.log("TRINO_STEP:golden frames\n");
                    let saved = host.renderer.internal_size();
                    let msaa = host.renderer.msaa() > 1;
                    // Single-sampled, like the PC goldens (WebGL2 has no MSAA).
                    host.renderer.set_msaa(false);
                    host.renderer.set_internal_size(GOLDEN.0, GOLDEN.1);
                    let screen = Vec2::new(GOLDEN.0 as f32, GOLDEN.1 as f32);
                    // Every frame but those the warm-up answers for.
                    if self.part != Part::Linear {
                        // The showcase river under its scene camera, the hero
                        // wading in (the 3DS's fourth golden, at the Web's size).
                        let mut g = Box::new(showcase::ShowcaseGame::blank());
                        showcase::perf::river_scene(&mut g, screen, &mut host.audio);
                        for _ in 0..3 {
                            g.render(&mut host.renderer);
                        }
                        reads.push(("showcase", Some(host.renderer.start_read_offscreen())));
                        // The castle64 hub (the first perf scene, a fresh game).
                        let hub = &castle64::perf::SCENES[0];
                        let mut g =
                            Box::new(castle64::perf::scene_game(hub, screen, &mut host.audio));
                        for _ in 0..3 {
                            g.render(&mut host.renderer);
                        }
                        reads.push(("castle64_hub", Some(host.renderer.start_read_offscreen())));
                        // One card per texture format, as sprites and textured
                        // 3D: what the `texture formats` probes check where a
                        // backend reads pixels back (the 3DS's fifth golden).
                        castle64::selftest::draw_texture_formats(&mut host.renderer, true);
                        reads.push((
                            "texture_formats",
                            Some(host.renderer.start_read_offscreen()),
                        ));
                        // Twenty lamps of a scene, the eight picked and the
                        // spot's shadow, from exported code (issue #176).
                        showcase::lanterns::frame(&mut host.renderer);
                        reads.push(("scene_lights", Some(host.renderer.start_read_offscreen())));
                        // The demo story's second panel (issue #380), its
                        // groups loaded from the bundles already downloaded.
                        match castle64::story_check::golden(&mut GroupHost(host)) {
                            Ok(()) => {
                                reads.push(("story", Some(host.renderer.start_read_offscreen())));
                                castle64::story_check::release(&mut host.platform);
                            }
                            Err(e) => self.failed = Some(e.into()),
                        }
                        // A decal around a corner and over a sill (issue #373).
                        match castle64::selftest::decals_picture(&mut GroupHost(host)) {
                            Ok(()) => {
                                reads.push((
                                    "decals_corner",
                                    Some(host.renderer.start_read_offscreen()),
                                ));
                                let group = castle64::selftest::DECALS_GROUP;
                                trino_core::Platform::unload_group(&mut host.platform, group);
                            }
                            Err(e) => self.failed = Some(e.into()),
                        }
                        // The `draw 2d` probes, on a frame read back over the
                        // next frames: in place, a browser gives no pixel.
                        if let Err(e) = castle64::selftest::draw_2d_frame(&mut host.renderer) {
                            self.failed = Some(e.into());
                        }
                        reads.push((DRAW_2D, Some(host.renderer.start_read_offscreen())));
                        // The same for the `liquid` probes.
                        if let Err(e) = castle64::selftest::liquid_frame(&mut host.renderer) {
                            self.failed = Some(e.into());
                        }
                        reads.push((LIQUID, Some(host.renderer.start_read_offscreen())));
                        // And stylized toon shading (base + linear light, ADR 0115).
                        for (name, linear) in TOON.into_iter().zip(castle64::selftest::TOON_FRAMES)
                        {
                            if let Err(e) =
                                castle64::selftest::toon_frame(&mut host.renderer, linear)
                            {
                                self.failed = Some(e.into());
                            }
                            reads.push((name, Some(host.renderer.start_read_offscreen())));
                        }
                        castle64::selftest::any_scale_frame(&mut host.renderer);
                        reads.push((ANY_SCALE, Some(host.renderer.start_read_offscreen())));
                        castle64::selftest::draw_order_frame(&mut host.renderer);
                        reads.push((DRAW_ORDER, Some(host.renderer.start_read_offscreen())));
                        castle64::selftest::draw_modes_frame(&mut host.renderer);
                        reads.push((DRAW_MODES, Some(host.renderer.start_read_offscreen())));
                        if !castle64::selftest::level_fade_frame(&mut host.renderer) {
                            self.failed = Some("level fade: a change of level is at once".into());
                        }
                        reads.push((LEVEL_FADE, Some(host.renderer.start_read_offscreen())));
                        for (version, name) in (0..).zip(RUNTIME_TEXTURES) {
                            let frame = castle64::selftest::runtime_textures_frame;
                            if let Err(e) = frame(&mut host.renderer, version) {
                                self.failed = Some(e.into());
                            }
                            reads.push((name, Some(host.renderer.start_read_offscreen())));
                        }
                        for (moment, name) in (0..).zip(KEPT_MESHES) {
                            castle64::selftest::kept_meshes_frame(&mut host.renderer, moment);
                            reads.push((name, Some(host.renderer.start_read_offscreen())));
                        }
                    }
                    // The linear light's: built ahead (`BlendWarm`), probed.
                    if self.part != Part::Main {
                        let frames = castle64::selftest::LINEAR_BLEND_FRAMES;
                        for (name, post) in LINEAR_BLEND.into_iter().zip(frames) {
                            castle64::selftest::linear_blend_frame(&mut host.renderer, post);
                            built_ahead(&host.renderer, name, &mut self.failed);
                            reads.push((name, Some(host.renderer.start_read_offscreen())));
                        }
                        castle64::selftest::planar_once_frame(&mut host.renderer);
                        reads.push((PLANAR_ONCE, Some(host.renderer.start_read_offscreen())));
                        let (packed, scene) = (
                            host.renderer.post_packed(),
                            host.renderer.scene_memory().scene,
                        );
                        js::log(&format!(
                            "TRINO_SCENE_BITS: 32-bit float targets {packed}, {scene} bytes a scene \
                             of {}x{}",
                            GOLDEN.0, GOLDEN.1,
                        ));
                        // WebGL2's one extension brings both float formats, so a
                        // browser with the wide one has the small one too
                        // (WebGPU's is a feature of its own: it may be missing).
                        let gl = host.renderer.adapter_info().contains("(Gl)");
                        let bytes = if packed { 4 } else { 8 };
                        if (gl && packed != host.renderer.post_hdr())
                            || (packed && scene != u64::from(GOLDEN.0 * GOLDEN.1) * bytes)
                        {
                            self.failed = Some(format!(
                                "scene bits: a 32-bit scene took {scene} bytes (packed {packed})"
                            ));
                        }
                        for (i, name) in LAMP_SHADOWS.into_iter().enumerate() {
                            castle64::selftest::lamp_shadow_frame(&mut host.renderer, i);
                            built_ahead(&host.renderer, name, &mut self.failed);
                            reads.push((name, Some(host.renderer.start_read_offscreen())));
                        }
                        for (i, step) in castle64::selftest::CASCADES_STEPS.into_iter().enumerate()
                        {
                            castle64::selftest::cascades_frame(&mut host.renderer, false, step);
                            built_ahead(&host.renderer, CASCADES, &mut self.failed);
                            // The third frame is like the two before it.
                            let drawn = host.renderer.frame_times().cascades_drawn;
                            if i == 2 && drawn >= 3 {
                                self.failed = Some(format!(
                                    "cascades: {drawn} maps drawn in a frame like the last"
                                ));
                            }
                        }
                        reads.push((CASCADES, Some(host.renderer.start_read_offscreen())));
                    }
                    // (Linear light too, built as they are drawn.)
                    if self.part != Part::Linear {
                        castle64::linear_sky::linear_sky_frame(&mut host.renderer);
                        reads.push((LINEAR_SKY, Some(host.renderer.start_read_offscreen())));
                        if let Err(e) =
                            castle64::surface_maps::surface_maps_frame(&mut host.renderer)
                        {
                            self.failed = Some(e.into());
                        }
                        reads.push((SURFACE_MAPS, Some(host.renderer.start_read_offscreen())));
                        castle64::selftest::cascades_frame(&mut host.renderer, true, 3);
                        reads.push((CASCADES_LINEAR, Some(host.renderer.start_read_offscreen())));
                        if let Err(e) = castle64::parallax::parallax_frame(&mut host.renderer) {
                            self.failed = Some(e.into());
                        }
                        reads.push((PARALLAX, Some(host.renderer.start_read_offscreen())));
                        host.renderer.upload_mesh(
                            castle64::parallax::SHARE_MODEL,
                            castle64::parallax::share_model(),
                        );
                        if let Err(e) = castle64::parallax::share_frame(&mut host.renderer) {
                            self.failed = Some(e.into());
                        }
                        reads.push((PARALLAX_SHARE, Some(host.renderer.start_read_offscreen())));
                        if let Err(e) = castle64::parallax::mark_frame(&mut host.renderer) {
                            self.failed = Some(e.into());
                        }
                        reads.push((PARALLAX_MARK, Some(host.renderer.start_read_offscreen())));
                        let began = host.platform.now_micros();
                        match density_view_frame(&mut host.renderer) {
                            Ok(true) => reads
                                .push((DENSITY_VIEW, Some(host.renderer.start_read_offscreen()))),
                            Ok(false) => js::log("TRINO_STEP:density view skipped: no views"),
                            Err(e) => self.failed = Some(e),
                        }
                        let ms = (host.platform.now_micros() - began) / 1000;
                        js::log(&format!("TRINO_DENSITY_VIEW_MS: {ms}"));
                        if let Err(e) = upload_palettes(&mut host.renderer) {
                            self.failed = Some(e);
                        }
                        castle64::surface_palette::frame(&mut host.renderer);
                        reads.push((SURFACE_PALETTE, Some(host.renderer.start_read_offscreen())));
                    }
                    host.renderer.set_internal_size(saved.0, saved.1);
                    host.renderer.set_msaa(msaa);
                    return Flow::Continue;
                }
                for (name, read) in reads.iter_mut() {
                    if let Some(r) = read
                        && let Some(px) = host.renderer.poll_read(r)
                    {
                        let (w, h) = r.size();
                        let pixel = |x: u32, y: u32| {
                            let at = ((y * w + x) * 4) as usize;
                            px.get(at..at + 4)
                                .map(|p| Color::rgba(p[0], p[1], p[2], p[3]))
                        };
                        let linear = LINEAR_BLEND.iter().position(|n| n == name);
                        if linear.is_some() || *name == PLANAR_ONCE {
                            let checked = match linear {
                                Some(i) => castle64::selftest::check_linear_blend(
                                    castle64::selftest::LINEAR_BLEND_FRAMES[i],
                                    pixel,
                                ),
                                None => castle64::selftest::check_planar_once((w, h), pixel),
                            };
                            match checked {
                                Ok(true) => {
                                    js::log(&format!("TRINO_STEP:{name} probed on a read back"))
                                }
                                Ok(false) => self.failed = Some(format!("{name}: no pixels")),
                                Err(e) => self.failed = Some(format!("{name}: {e}")),
                            }
                        } else if *name == CASCADES || *name == CASCADES_LINEAR {
                            match castle64::selftest::check_cascades((w, h), pixel) {
                                Ok(true) => {
                                    js::log(&format!("TRINO_STEP:{name} probed on a read back"))
                                }
                                Ok(false) => self.failed = Some(format!("{name}: no pixels")),
                                Err(e) => self.failed = Some(e.into()),
                            }
                        } else if let Some(i) = LAMP_SHADOWS.iter().position(|n| n == name) {
                            match castle64::selftest::check_lamp_shadow(i, (w, h), pixel) {
                                Ok(true) => {
                                    js::log(&format!("TRINO_STEP:{name} probed on a read back"))
                                }
                                Ok(false) => self.failed = Some(format!("{name}: no pixels")),
                                Err(e) => self.failed = Some(e.into()),
                            }
                        } else if let Some(i) = TOON.iter().position(|n| n == name) {
                            let caps = host.renderer.caps();
                            let linear = castle64::selftest::TOON_FRAMES[i];
                            match castle64::selftest::check_toon(caps, linear, (w, h), pixel) {
                                Ok(Some((max_diff, probed))) => js::log(&format!(
                                    "TRINO_STEP:{name} probed on a read back ({probed} px, max_diff={max_diff}/255)"
                                )),
                                Ok(None) => self.failed = Some(format!("{name}: no pixels")),
                                Err(e) => self.failed = Some(e.into()),
                            }
                        } else if [
                            DRAW_2D,
                            LIQUID,
                            ANY_SCALE,
                            DRAW_ORDER,
                            DRAW_MODES,
                            LEVEL_FADE,
                            LINEAR_SKY,
                            SURFACE_MAPS,
                            SURFACE_PALETTE,
                            PARALLAX,
                            PARALLAX_SHARE,
                            PARALLAX_MARK,
                            DENSITY_VIEW,
                        ]
                        .contains(name)
                            || RUNTIME_TEXTURES.contains(name)
                            || KEPT_MESHES.contains(name)
                        {
                            let caps = host.renderer.caps();
                            let checked = if *name == DENSITY_VIEW {
                                check_density_view((w, h), pixel)
                            } else if *name == LIQUID {
                                castle64::selftest::check_liquid(caps, (w, h), pixel)
                            } else if *name == ANY_SCALE {
                                castle64::selftest::check_any_scale(caps, (w, h), pixel)
                            } else if *name == DRAW_ORDER {
                                castle64::selftest::check_draw_order(caps, (w, h), pixel)
                            } else if *name == DRAW_MODES {
                                castle64::selftest::check_draw_modes(caps, (w, h), pixel)
                            } else if *name == LEVEL_FADE {
                                castle64::selftest::check_level_fade((w, h), pixel)
                            } else if let Some(v) = RUNTIME_TEXTURES.iter().position(|n| n == name)
                            {
                                let check = castle64::selftest::check_runtime_textures;
                                check(caps, (w, h), v as u64, pixel)
                            } else if let Some(m) = KEPT_MESHES.iter().position(|n| n == name) {
                                let check = castle64::selftest::check_kept_meshes;
                                check(caps, (w, h), m, pixel)
                            } else if *name == LINEAR_SKY {
                                js::trino_frame("linear_sky", w, h, &px);
                                castle64::linear_sky::check_linear_sky(caps, (w, h), pixel)
                            } else if *name == SURFACE_MAPS {
                                js::trino_frame("surface_maps", w, h, &px);
                                castle64::surface_maps::check_surface_maps(caps, (w, h), pixel)
                                    .map(|worst| worst.is_some())
                            } else if *name == SURFACE_PALETTE {
                                castle64::surface_palette::check(caps, (w, h), pixel)
                                    .map(|worst| worst.is_some())
                            } else if *name == PARALLAX {
                                js::trino_frame("parallax", w, h, &px);
                                castle64::parallax::check_parallax(caps, (w, h), pixel)
                                    .map(|moved| moved.is_some())
                            } else if *name == PARALLAX_SHARE {
                                castle64::parallax::check_share(caps, (w, h), pixel)
                                    .map(|spared| spared.is_some())
                            } else if *name == PARALLAX_MARK {
                                castle64::parallax::check_mark(caps, (w, h), pixel)
                                    .map(|moved| moved.is_some())
                            } else {
                                // A golden too: the turned cards (#249).
                                js::trino_frame("draw_2d", w, h, &px);
                                castle64::selftest::check_draw_2d(caps, (w, h), pixel)
                            };
                            match checked {
                                Ok(true) => {
                                    js::log(&format!("TRINO_STEP:{name} probed on a read back"))
                                }
                                Ok(false) => self.failed = Some(format!("{name}: no pixels")),
                                Err(e) => self.failed = Some(e.into()),
                            }
                        } else {
                            js::trino_frame(name, w, h, &px);
                            js::log(&format!("TRINO_STEP:golden frame {name} {w}x{h}"));
                        }
                        *read = None;
                    }
                }
                if reads.iter().all(|(_, r)| r.is_none()) {
                    self.stage = Stage::Done;
                }
            }
            Stage::Done => {
                js::log(&host.meter.line("selftest"));
                js::log(&host.audio_line());
                // The page's last call (issue #221) writes a save, as a game
                // does: the harness leaves the page and finds one slot newer.
                host.note_update();
                host.on_closing(|host| {
                    if let Err(e) = host.platform.save_write(b"written while closing") {
                        js::log(&format!("closing: {e:?}"));
                    }
                });
                match self.failed.take() {
                    None => {
                        js::log("TRINO_TEST_PASS");
                        js::trino_finish(true, None);
                    }
                    Some(e) => js::trino_finish(false, Some(e)),
                }
                return Flow::Stop;
            }
        }
        host.end_frame();
        Flow::Continue
    }
}

/// How long `open url` waits for the harness's click before it skips (a
/// person who opened `?selftest` by hand may never click).
const OPEN_URL_WAIT_US: u64 = 20_000_000;
/// Where the harness expects the tab (`tools/web-test/run.mjs` serves it).
const OPEN_URL_PATH: &str = "/trino-open-url-test";

/// Step `save capacity web` (issue #221, items 2 & 3): writes exactly
/// `save_capacity()` bytes (1 MiB, `"T3"` slot format) into `localStorage` and
/// reads them back byte for byte, rejects `save_capacity() + 1`, and proves a
/// corrupted save pair is kept aside under `<key>.corrupted` before the next
/// write replaces it.
fn save_capacity_web(host: &mut WebHost) -> Result<(), String> {
    use trino_core::{Caps, SaveError, SaveFault, SaveStatus};
    let p = &mut host.platform;
    let cap = p.save_capacity();
    if cap != Caps::WEB.save_bytes as usize {
        return Err(format!(
            "expected {} B capacity, got {cap}",
            Caps::WEB.save_bytes
        ));
    }
    // One byte past the limit must fail with TooLarge.
    let mut big = vec![0u8; cap + 1];
    for (i, b) in big.iter_mut().enumerate() {
        *b = (i.wrapping_mul(31).wrapping_add(7) & 0xFF) as u8;
    }
    if p.save_write(&big)
        != Err(SaveError::TooLarge {
            len: cap + 1,
            capacity: cap,
        })
    {
        return Err("save_capacity() + 1 was not rejected with TooLarge".into());
    }
    // Exactly save_capacity() bytes must round-trip through localStorage in
    // both slots (A and B), and survive corruption with a full 1 MiB backup.
    p.save_write(&big[..cap])
        .map_err(|e| format!("1 MiB write A failed: {e:?}"))?;
    let mut big_b = big[..cap].to_vec();
    big_b[0] ^= 0xFF;
    p.save_write(&big_b)
        .map_err(|e| format!("1 MiB write B failed: {e:?}"))?;
    let mut back = vec![0u8; cap];
    let n = p
        .save_read(&mut back)
        .map_err(|e| format!("1 MiB read failed: {e:?}"))?;
    if n != cap || p.save_status() != SaveStatus::Ok || back != big_b {
        return Err(format!(
            "1 MiB read-back mismatch (n={n}, status={:?})",
            p.save_status()
        ));
    }
    p.save_fault(SaveFault::FlipAll)
        .map_err(|e| format!("fault all 1 MiB: {e:?}"))?;
    let mut small = [0u8; 64];
    let n = p
        .save_read(&mut small)
        .map_err(|e| format!("corrupted read: {e:?}"))?;
    if n != 0 || p.save_status() != SaveStatus::Corrupted {
        return Err(format!(
            "expected Corrupted after FlipAll, got n={n} status={:?}",
            p.save_status()
        ));
    }
    p.save_write(b"web-after-corrupt")
        .map_err(|e| format!("write after corrupt: {e:?}"))?;
    if !p.save_corrupted_backup() {
        return Err("save_corrupted_backup() is false after overwriting a corrupted save".into());
    }
    let n = p
        .save_read(&mut small)
        .map_err(|e| format!("read after corrupt: {e:?}"))?;
    if &small[..n] != b"web-after-corrupt" || p.save_status() != SaveStatus::Ok {
        return Err("save after corruption did not read back intact".into());
    }
    // Leave an intact small save in both slots for the rest of the harness.
    p.save_write(b"trino-save-v1")
        .map_err(|e| format!("restore save: {e:?}"))?;
    if !p.save_corrupted_backup() {
        return Err("a later normal save lost the corrupted backup".into());
    }
    Ok(())
}

/// Step `host services`, the half a page can check alone (#200): the
/// display density is the browser's `devicePixelRatio`; a page can't quit but
/// can open addresses; a bad address is `Invalid` whatever the gesture; and
/// **with no gesture a good address is refused and nothing opens**.
fn host_services_refusals(host: &mut WebHost) -> Result<(), String> {
    use trino_core::OpenUrlError as E;
    let p = &mut host.platform;
    let d = p.display_density();
    if !(trino_core::density::MIN..=trino_core::density::MAX).contains(&d) {
        return Err(format!("display_density {d} is out of range"));
    }
    if p.can_quit() {
        return Err("a page claims it can quit".into());
    }
    p.request_quit(); // a no-op: the page is still here on the next line
    if !p.can_open_url() {
        return Err("a page can't open addresses".into());
    }
    // Cursor control (issue #221, item 4): supported on Web, defaults to
    // Normal, switches cleanly through Hidden and back to Normal, and reports
    // Normal while a Locked request has not been granted by the browser.
    if !host.renderer.caps().cursor_control {
        return Err("Caps::WEB.cursor_control is false".into());
    }
    if p.cursor() != trino_core::CursorMode::Normal {
        return Err("cursor did not start Normal".into());
    }
    p.set_cursor(trino_core::CursorMode::Hidden);
    if p.cursor() != trino_core::CursorMode::Hidden {
        return Err("cursor did not become Hidden".into());
    }
    p.set_cursor(trino_core::CursorMode::Locked);
    if p.cursor() != trino_core::CursorMode::Normal {
        return Err("ungranted Locked must still report Normal".into());
    }
    p.set_cursor(trino_core::CursorMode::Normal);
    if p.cursor() != trino_core::CursorMode::Normal {
        return Err("cursor did not return to Normal".into());
    }
    for bad in [
        "",
        "javascript:alert(1)",
        "https://a b/",
        "ftp://example.com/",
    ] {
        if p.open_url(bad) != Err(E::Invalid) {
            return Err(format!("{bad:?} was not refused as invalid"));
        }
    }
    // The strict rule's own proof: a good address with no gesture to spend.
    p.forget_gesture();
    let url = trino_platform_web::WebPlatform::same_origin_url(OPEN_URL_PATH)
        .ok_or("the page has no origin")?;
    match p.open_url(&url) {
        Err(E::NeedsGesture) => Ok(()),
        other => Err(format!("without a gesture, open_url answered {other:?}")),
    }
}

/// One frame of step `open url`, the other half (#200): it waits for a new
/// click, key or tap (the harness clicks the page and expects exactly one
/// tab), then opens a tab on it, then proves the gesture was spent: a second
/// request in the same frame is refused. `Ok(true)` when through or skipped
/// (nobody clicked: a hand-run self-test).
fn open_url_frame(
    since: &mut Option<u64>,
    host: &mut WebHost,
    now_us: u64,
) -> Result<bool, String> {
    use trino_core::OpenUrlError as E;
    let Some(start) = *since else {
        // Start with no gesture in hand: only a press from now on counts.
        host.platform.forget_gesture();
        *since = Some(now_us);
        host.platform
            .log("TRINO_STEP:open url waits for a gesture\n");
        js::trino_info("open_url", "waiting");
        return Ok(false);
    };
    let url = trino_platform_web::WebPlatform::same_origin_url(OPEN_URL_PATH)
        .ok_or("open url: the page has no origin")?;
    match host.platform.open_url(&url) {
        Ok(()) => {
            if host.platform.open_url(&url) != Err(E::NeedsGesture) {
                return Err("open url: one gesture opened two tabs".into());
            }
            host.platform
                .log("TRINO_STEP:open url opened one tab on a gesture and refused a second\n");
            Ok(true)
        }
        Err(E::NeedsGesture) if now_us - start > OPEN_URL_WAIT_US => {
            js::trino_info("open_url", "skipped");
            host.platform
                .log("TRINO_STEP:open url skipped: no gesture reached the page\n");
            Ok(true)
        }
        Err(E::NeedsGesture) => Ok(false),
        Err(e) => Err(format!("open url: {}", e.label())),
    }
}

/// One frame of `audio codecs`; `Ok(true)` when it is through (or skipped
/// on a browser without Web Audio).
fn audio_frame(a: &mut AudioRun, host: &mut WebHost, now_us: u64) -> Result<bool, String> {
    if !host.audio.has_web_audio() {
        js::log("TRINO_STEP:audio codecs skipped: no Web Audio in this browser (silent backend)");
        return Ok(true);
    }
    if !host.audio.running() {
        let since = *a.waiting_since.get_or_insert_with(|| {
            js::log(&format!(
                "TRINO_STEP:audio codecs waits for the audio context ({})",
                host.audio.state()
            ));
            now_us
        });
        if now_us - since > AUDIO_WAIT_US {
            return Err(format!(
                "audio codecs: the audio context never ran ({} after {} s): no audio \
                 output, or no gesture reached the page",
                host.audio.state(),
                AUDIO_WAIT_US / 1_000_000
            ));
        }
        return Ok(false);
    }
    let gap = now_us.saturating_sub(a.last);
    a.last = now_us;
    if a.started.is_none() {
        a.smooth = if gap < SMOOTH_GAP_US { a.smooth + 1 } else { 0 };
        let since = *a.waiting_since.get_or_insert(now_us);
        if a.smooth < SMOOTH_FRAMES && now_us - since < AUDIO_WAIT_US {
            return Ok(false);
        }
        if a.smooth < SMOOTH_FRAMES {
            js::log("TRINO_STEP:audio codecs starts on uneven frames (they never settled)");
        }
        a.started = Some(now_us);
    } else {
        a.max_gap = a.max_gap.max(gap);
    }
    a.frames += 1;
    let timing = |a: &AudioRun, host: &WebHost| {
        format!(
            "{} frames in {} ms (longest gap {} ms), audio clock {:.3} s",
            a.frames,
            (now_us - a.started.unwrap_or(now_us)) / 1000,
            a.max_gap / 1000,
            host.audio.current_time()
        )
    };
    if let Some(c) = &mut a.control {
        let (done, t) = (c.step(&mut host.audio, now_us as u32), c.took);
        return match done {
            Ok(false) => Ok(false),
            Ok(true) => {
                js::log(&format!(
                    "TRINO_STEP:audio control ok: pitch 2x {} us, 1x {} us, 0.5x {} us ({})",
                    t[0],
                    t[1],
                    t[2],
                    timing(a, host)
                ));
                Ok(true)
            }
            Err(e) => Err(format!("{e} ({})", timing(a, host))),
        };
    }
    match a.step.step(&mut host.audio) {
        Ok(false) => Ok(false),
        Ok(true) => {
            let s = a.step.streamed;
            js::log(&host.audio_line());
            js::log(&format!(
                "TRINO_STEP:audio codecs ok, {}: rate={} streamed_frames={} \
                 stream_bytes={} resident_bytes={} underruns={}",
                timing(a, host),
                host.audio.sample_rate(),
                s.streamed_frames,
                s.stream_bytes,
                s.resident_bytes,
                s.underruns
            ));
            host.platform.log("TRINO_STEP:audio control\n");
            a.control = Some(castle64::selftest::AudioControl::new());
            Ok(false)
        }
        Err(e) => {
            js::log(&host.audio_line());
            Err(format!("{e} ({})", timing(a, host)))
        }
    }
}

/// The browser's transcoder against the bake's: each Basis mode's fixture
/// (`xtask/src/web.rs` `ktx2_fixtures`) decodes to RGBA8 exactly as
/// Binomial's native transcoder did at build time, and transcodes to the
/// GPU format this browser uses.
fn ktx2_check(host: &mut WebHost) -> Result<(), String> {
    use trino_core::BlobId;
    /// The transcoder's RGBA32, and the GPU targets by name.
    const RGBA32: u32 = 13;
    let gpu = match host.texture_target {
        trino_platform_web::TextureTarget::Bc => Some(6),
        trino_platform_web::TextureTarget::Etc2 => Some(1),
        trino_platform_web::TextureTarget::Astc => Some(10),
        trino_platform_web::TextureTarget::Rgba8 => None,
    };
    for mode in ["etc1s", "uastc"] {
        let file = host
            .platform
            .blob(BlobId::from_path(&format!("web/ktx2_{mode}")))
            .ok_or("fixture missing from the pack")?;
        let want = host
            .platform
            .blob(BlobId::from_path(&format!("web/ktx2_{mode}.rgba")))
            .ok_or("expected decode missing from the pack")?;
        let out = js::trino_transcode_ktx2(file, RGBA32).map_err(|e| format!("{mode}: {e:?}"))?;
        let got = js_sys::Uint8Array::new(&out.get(3)).to_vec();
        if got != want {
            let differ = got.iter().zip(want).filter(|(a, b)| a != b).count();
            return Err(format!(
                "{mode}: the browser's decode differs from the bake's ({differ} bytes of {})",
                want.len()
            ));
        }
        if let Some(f) = gpu {
            let out = js::trino_transcode_ktx2(file, f).map_err(|e| format!("{mode}: {e:?}"))?;
            let len = js_sys::Uint8Array::new(&out.get(3)).length();
            if len == 0 {
                return Err(format!(
                    "{mode}: empty {} transcode",
                    host.texture_target.name()
                ));
            }
        }
    }
    js::log(&format!(
        "TRINO_STEP:ktx2 transcode etc1s+uastc decode exact, gpu target {}",
        host.texture_target.name()
    ));
    Ok(())
}

/// One castle64 frame of the run (the 3DS self-test's script): settle,
/// walk toward the castle, jump and land, then the bot to the star.
/// `Ok(true)` when the bot is done.
fn castle_frame(c: &mut CastleRun, host: &mut WebHost, frame_no: &mut u32) -> Result<bool, String> {
    let idle = InputState::default();
    let mut fwd = InputState::default();
    fwd.set(Button::DpadUp, true);
    let mut jump = InputState::default();
    jump.set(Button::A, true);
    let input = match c.phase {
        // 0) 60 frames: gravity settles the player on the hub floor.
        0 => idle,
        // 1) 30 frames walking toward the castle (+Z).
        1 => fwd,
        // 2) 14 frames holding A (variable-height jump), 3) falling.
        2 => jump,
        3 => idle,
        _ => c.bot.drive(&c.game),
    };
    c.game.update(&input, &mut host.audio, DT);
    if (*frame_no).is_multiple_of(4) {
        c.game.render(&mut host.renderer);
    }
    *frame_no += 1;
    c.frames += 1;
    let g = &c.game;
    match c.phase {
        0 if c.frames == 60 => {
            if !g.on_ground || g.vel.y != 0.0 {
                return Err(format!(
                    "castle64 did not settle: on_ground={}",
                    g.on_ground
                ));
            }
            (c.ground_y, c.z0, c.peak) = (g.pos.y, g.pos.z, g.pos.y);
            (c.phase, c.frames) = (1, 0);
        }
        1 if c.frames == 30 => {
            let walked = g.pos.z - c.z0;
            if walked < 1.5 {
                return Err(format!("castle64 walked only {walked}"));
            }
            (c.phase, c.frames) = (2, 0);
        }
        2 if c.frames == 14 => (c.phase, c.frames) = (3, 0),
        3 => {
            c.peak = c.peak.max(g.pos.y);
            if g.on_ground {
                if c.peak < c.ground_y + 1.0 {
                    return Err(format!(
                        "castle64 jump peak {} vs ground {}",
                        c.peak, c.ground_y
                    ));
                }
                if (g.pos.y - c.ground_y).abs() > 0.01 {
                    return Err(format!("castle64 landing y {} vs {}", g.pos.y, c.ground_y));
                }
                (c.phase, c.frames) = (4, 0);
            } else if c.frames > 150 {
                return Err("castle64 never landed".into());
            }
        }
        4 => {
            if c.bot.done() {
                if g.star_count() != 1 || g.level != 0 {
                    return Err(format!(
                        "castle64 bot run ended with {} stars, level {}",
                        g.star_count(),
                        g.level
                    ));
                }
                return Ok(true);
            }
            if c.bot.frames_in_step() > 1800 || c.frames > 60 * 100 {
                return Err(format!("castle64 bot stuck at step {}", c.bot.step_index()));
            }
        }
        _ => {}
    }
    Ok(false)
}

/// The `surface palette` step's two palettes (issue #367) and their meshes:
/// six and twelve layers, which GL would read as a cube map without the
/// padding layer.
fn upload_palettes(renderer: &mut trino_platform_web::PcRenderer) -> Result<(), String> {
    use castle64::surface_palette as step;
    use trino_core::palette::{PaletteId, array_layers};
    use trino_platform_web::PaletteArray;
    for (name, model, n) in step::PALETTES {
        let id = PaletteId::from_name(name);
        renderer
            .upload_palette(id, &step::table(n))
            .map_err(|e| format!("{name}: {e}"))?;
        for (k, which) in [PaletteArray::Color, PaletteArray::Maps]
            .into_iter()
            .enumerate()
        {
            let data: Vec<_> = (0..array_layers(n))
                .map(|i| step::layer(n, i)[k].clone())
                .collect();
            let levels: Vec<[&[u8]; 1]> = data.iter().map(|l| [l.as_slice()]).collect();
            let refs: Vec<&[&[u8]]> = levels.iter().map(|l| l.as_slice()).collect();
            if !renderer.upload_palette_layers(id, which, None, &refs) {
                return Err(format!("{name}: its layers were refused"));
            }
        }
        renderer.upload_mesh(trino_core::ModelId::from_path(model), step::mesh(name, n));
    }
    Ok(())
}
