//! The N64 draws the walk at `DRAW_SCALE` (`src/scale.rs`): every frame of the
//! bot's walk, drawn at a quarter and at full size, puts each draw, lamp and
//! length of fog and shadow in the same place of the picture. (The host draws
//! the PC's export of the street; the scaling code is the console's.)

use std::cell::Cell;
use trino_core::{DynVertex, DynamicMesh};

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


#[test]
fn zz_count_far_land() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/zz_variants.txt")).unwrap();
    let screen = Vec2::new(320.0, 240.0);
    let mut game = OldStreetGame::new(screen);
    let mut platform = Loaded(Cell::new(0));
    let mut bot = Bot::new();
    let mut cameras = Vec::new();
    while !bot.done() && cameras.len() < 3600 {
        let input = bot.input(&game.sim);
        game.update_with(&mut platform, &input, &mut Silent, DT);
        let mut out = Frame::default();
        game.render(&mut out);
        cameras.push(out.camera);
    }
    let k = 0.25f32;
    let light = Light { fog: trino_core::Fog { color: Color::WHITE, near: 24.0 * k, far: 520.0 * k }, ..trino_core::render3d::DEFAULT_LIGHT };
    for block in text.split("\n\n").filter(|b| !b.trim().is_empty()) {
        let name = block.lines().next().unwrap();
        let (mut vertices, mut indices) = (Vec::new(), Vec::new());
        for (i, l) in block.lines().skip(1).enumerate() {
            let v: Vec<f32> = l.split_whitespace().map(|x| x.parse().unwrap()).collect();
            vertices.push(DynVertex { position: Vec3::new(v[0], v[1], v[2]), normal: Vec3::new(0.0, 1.0, 0.0), color: Color::WHITE, uv: Vec2::new(v[3], v[4]) });
            indices.push(i as u16);
        }
        for flip in [false, true] {
            let mut idx = indices.clone();
            if flip {
                for t in idx.chunks_mut(3) {
                    t.swap(1, 2);
                }
            }
            let m = DynamicMesh { vertices: &vertices, indices: &idx, uvs: true, texture: None, keep: None };
            let mut blob = vec![0u8; m.tmdl_len().unwrap()];
            m.write_tmdl(&mut blob).unwrap();
            let tmdl = trino_core::render3d::Mesh::from_tmdl(&blob).unwrap();
            let mut scratch = trino_core::render3d::TnlScratch::default();
            let (mut out, mut split, mut n) = (0u64, 0u64, 0u64);
            for c in cameras.iter().skip(60) {
                let cam = Camera3 { eye: c.eye, target: c.target, ..*c };
                let ctx = trino_core::render3d::TnlContext::new(&cam, &light, screen);
                let root = Mat34::from_rotation_scale_translation(Vec3::ZERO, Vec3::new(k, k, k), Vec3::ZERO);
                let s = trino_core::render3d::tessellate_with(&ctx, &mut scratch, &tmdl, &root, &ModelParams::DEFAULT, &mut |_| {});
                out += s.emitted as u64;
                split += s.splits as u64;
                n += 1;
            }
            eprintln!("FAR {name} flip={flip}: tris={} out/frame={:.1} splits/frame={:.1}", indices.len() / 3, out as f64 / n as f64, split as f64 / n as f64);
        }
    }
}
