//! The N64 draws the walk at `DRAW_SCALE` (`src/scale.rs`): every frame of the
//! bot's walk, drawn at a quarter and at full size, puts each draw, lamp,
//! receiver and length of fog and shadow in the same place of the picture.

use std::cell::Cell;

use old_street::{OldStreetGame, bot::Bot};
use trino_core::shadow::ShadowPlane;
use trino_core::{
    Audio, Camera3, Caps, Color, Game, GroupId, Light, LoadState, LocalLight, Mat34, Material,
    ModelId, ModelParams, MusicId, Platform, Renderer, ShadowCast, ShadowSettings, SoundId,
    SpriteId, SpriteParams, Transform3, Vec2, Vec3,
};

const DT: f32 = 1.0 / 60.0;
const K: f32 = 0.25;

struct Silent;

impl Audio for Silent {
    fn play_sound(&mut self, _: SoundId) {}
    fn play_music(&mut self, _: MusicId, _: bool) {}
    fn stop_music(&mut self) {}
    fn set_master_volume(&mut self, _: f32) {}
}

/// Every group is loaded.
struct Loaded(Cell<u64>);

impl Platform for Loaded {
    fn now_micros(&self) -> u64 {
        self.0.set(self.0.get() + 1);
        self.0.get()
    }

    fn log(&self, _: &str) {}

    fn group_state(&self, _: GroupId) -> LoadState {
        LoadState::Ready
    }
}

/// What a frame handed the renderer.
#[derive(Default)]
struct Frame {
    camera: Camera3,
    light: Option<Light>,
    shadows: Option<ShadowSettings>,
    receivers: Vec<ShadowPlane>,
    lamps: Vec<LocalLight>,
    draws: Vec<(ModelId, Mat34, ShadowCast)>,
}

impl Renderer for Frame {
    fn caps(&self) -> &Caps {
        &Caps::PC
    }

    fn begin_frame(&mut self, _: Color) {
        *self = Frame::default();
    }

    fn set_camera(&mut self, camera: &Camera3) {
        self.camera = *camera;
    }

    fn set_light(&mut self, light: &Light) {
        self.light = Some(*light);
    }

    fn set_shadows(&mut self, shadows: Option<&ShadowSettings>) {
        self.shadows = shadows.copied();
    }

    fn set_shadow_receivers(&mut self, receivers: &[ShadowPlane]) {
        self.receivers = receivers.to_vec();
    }

    fn set_local_lights(&mut self, lights: &[LocalLight]) {
        self.lamps = lights.to_vec();
    }

    fn draw_sprite(&mut self, _: SpriteId, _: Vec2, _: &SpriteParams) {}

    fn draw_model(&mut self, _: ModelId, _: &Transform3, _: Material, _: &ModelParams) {
        panic!("the walk draws by matrix");
    }

    fn draw_model_matrix(&mut self, model: ModelId, m: &Mat34, _: Material, p: &ModelParams) {
        self.draws.push((model, *m, p.shadow));
    }

    fn end_frame(&mut self) {}
}

#[track_caller]
fn times_k(scaled: f32, full: f32, what: &str, frame: u32) {
    let want = full * K;
    assert!(
        scaled == want || (scaled - want).abs() <= 1e-4 * want.abs().max(1.0),
        "frame {frame}: {what} is {scaled}, not {want}"
    );
}

#[track_caller]
fn point(scaled: Vec3, full: Vec3, what: &str, frame: u32) {
    times_k(scaled.x, full.x, what, frame);
    times_k(scaled.y, full.y, what, frame);
    times_k(scaled.z, full.z, what, frame);
}

#[test]
fn the_scaled_frame_places_everything_as_the_full_one() {
    let screen = Vec2::new(320.0, 240.0);
    let mut games = [OldStreetGame::new(screen), OldStreetGame::new(screen)];
    games[0].set_draw_scale(1.0);
    games[1].set_draw_scale(K);
    let mut platforms = [Loaded(Cell::new(0)), Loaded(Cell::new(0))];
    let mut bot = Bot::new();
    let (mut lamps, mut receivers, mut blobs, mut frame) = (0, 0, 0, 0u32);
    while !bot.done() && frame < 3600 {
        let input = bot.input(&games[0].sim);
        let mut seen = [Frame::default(), Frame::default()];
        for ((game, platform), out) in games.iter_mut().zip(&mut platforms).zip(&mut seen) {
            game.update_with(platform, &input, &mut Silent, DT);
            game.render(out);
        }
        let [full, small] = &seen;
        point(small.camera.eye, full.camera.eye, "the eye", frame);
        point(small.camera.target, full.camera.target, "the target", frame);
        assert_eq!(small.camera.fov_y, full.camera.fov_y);
        // The overlay's own near plane, at any scale.
        assert_eq!(small.camera.near_plane(), full.camera.near_plane());

        assert_eq!(small.draws.len(), full.draws.len(), "frame {frame}: draws");
        for (s, f) in small.draws.iter().zip(&full.draws) {
            assert_eq!(s.0, f.0, "frame {frame}: the model");
            let axes = [
                Vec3::ZERO,
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(0.0, 1.0, 0.0),
                Vec3::new(0.0, 0.0, 1.0),
            ];
            for p in axes {
                point(
                    s.1.transform_point(p),
                    f.1.transform_point(p),
                    "a draw",
                    frame,
                );
            }
            match (s.2, f.2) {
                (ShadowCast::Blob { radius: s }, ShadowCast::Blob { radius: f })
                | (ShadowCast::Auto { blob_radius: s }, ShadowCast::Auto { blob_radius: f }) => {
                    times_k(s, f, "a blob", frame);
                    blobs += 1;
                }
                (s, f) => assert_eq!(s, f, "frame {frame}: a cast"),
            }
        }

        let (s, f) = (small.light.unwrap(), full.light.unwrap());
        times_k(s.fog.near, f.fog.near, "the fog's near", frame);
        times_k(s.fog.far, f.fog.far, "the fog's far", frame);

        assert_eq!(small.shadows.is_some(), full.shadows.is_some());
        if let (Some(s), Some(f)) = (small.shadows, full.shadows) {
            times_k(s.distance, f.distance, "the shadows' reach", frame);
            times_k(s.fade_distance, f.fade_distance, "the shadows' fade", frame);
            times_k(s.normal_bias, f.normal_bias, "the normal bias", frame);
        }

        assert_eq!(small.receivers.len(), full.receivers.len());
        for (s, f) in small.receivers.iter().zip(&full.receivers) {
            point(s.point, f.point, "a receiver", frame);
            times_k(s.half.x, f.half.x, "a receiver's width", frame);
            times_k(s.half.y, f.half.y, "a receiver's depth", frame);
        }

        assert_eq!(small.lamps.len(), full.lamps.len(), "frame {frame}: lamps");
        for (s, f) in small.lamps.iter().zip(&full.lamps) {
            point(s.pos, f.pos, "a lamp", frame);
            times_k(s.radius, f.radius, "a lamp's reach", frame);
        }

        lamps += small.lamps.len();
        receivers += small.receivers.len();
        frame += 1;
    }
    assert!(bot.done(), "the bot stopped at step {}", bot.step());
    // The walk reached everything the comparison is about.
    assert!(
        lamps > 0 && receivers > 0 && blobs > 0,
        "{lamps} lamps, {receivers} receivers, {blobs} blobs"
    );
}

/// What `Scale` leaves out: the console's street must have none of it.
#[test]
fn the_consoles_street_has_no_length_the_scale_misses() {
    let code = include_str!("../src/street_n64.rs");
    assert!(!code.contains("glow: Some"), "a glow has a size");
}
