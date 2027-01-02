//! MEASUREMENT ONLY (package 7, not committed): variants of the old street and
//! three small scenes, switched from the page by `globalThis.__bench =
//! [surfaceOff, cascades, rendererBits, streetBits, camera, scene]`.

use trino_core::foliage::{Foliage, FoliageView};
use trino_core::mip::{MipAlpha, downsample_rgba8_with};
use trino_core::palette::{ENTRY_USED, PaletteId, array_layers};
use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
use trino_core::wind::Wind;
use trino_core::{
    BakedScene, BlobId, Color, DynVertex, DynamicMesh, GroupId, LoadState, Mat34, Material, ModelId,
    ModelParams, Platform, QualityPreset, QualitySettings, Renderer, SpriteId, SurfaceSetting,
    TexFilter, Vec3,
};
use trino_platform_web::{PaletteArray, WebHost};

const SIDE: u32 = 512;
const SURFACES: usize = 3;
const PICTURE: SpriteId = SpriteId(77);
const LAYERS: i8 = 8;
const LAWN: &[u8] = include_bytes!("bench_lawn.tfol");
const GROUND: ModelId = ModelId(900);

#[derive(Default)]
pub struct Bench {
    seen: Vec<u32>,
    preset: Option<QualityPreset>,
    uploaded: [bool; 3],
    time: f32,
}

fn read() -> Vec<u32> {
    let v = js_sys::Reflect::get(&js_sys::global(), &"__bench".into()).ok();
    match v.filter(|v| !v.is_undefined()) {
        Some(v) => js_sys::Array::from(&v)
            .iter()
            .map(|x| x.as_f64().unwrap_or(0.0) as u32)
            .collect(),
        None => vec![0; 6],
    }
}

impl Bench {
    pub fn new(preset: Option<String>) -> Bench {
        Bench {
            preset: preset.and_then(|p| match p.as_str() {
                "medium" => Some(QualityPreset::Medium),
                "high" => Some(QualityPreset::High),
                _ => None,
            }),
            ..Bench::default()
        }
    }

    /// Apply the page's variant; `true` when a small scene replaced the game's
    /// frame.
    pub fn frame(&mut self, host: &mut WebHost) -> bool {
        let Some(preset) = self.preset else {
            return false;
        };
        let now = read();
        if now != self.seen {
            let mut q = QualitySettings::preset(preset);
            q.dynamic_resolution = None;
            q.render_scale = 1.0;
            if now[0] != 0 {
                q.surface = SurfaceSetting::Off;
            }
            if now[1] != 0 {
                q.shadow_cascades = now[1] as u8;
            }
            host.renderer.apply_quality(&q);
            trino_render_wgpu::BENCH.store(now[2], core::sync::atomic::Ordering::Relaxed);
            host.renderer.bench_flush();
            old_street::BENCH_OFF.store(now[3], core::sync::atomic::Ordering::Relaxed);
            old_street::BENCH_CAM.store(now[4], core::sync::atomic::Ordering::Relaxed);
            trino_platform_web::js::log(&format!("BENCH {:?}", now));
            self.seen = now;
        }
        let scene = self.seen[5];
        if scene == 0 {
            return false;
        }
        host.pump_groups();
        self.time += 1.0 / 60.0;
        match scene {
            1..=3 => self.palette(host, scene),
            4 | 5 => self.paint(host, scene == 5),
            _ => self.lawn(host, scene),
        }
        true
    }

    fn palette(&mut self, host: &mut WebHost, scene: u32) {
        let r = &mut host.renderer;
        let entries = [None, Some([0u8, 0, 0]), Some([0, 1, 2])][scene as usize - 1];
        if !self.uploaded[0] {
            self.uploaded[0] = true;
            upload_palette(r);
            for (k, e) in [None, Some([0u8, 0, 0]), Some([0, 1, 2])].into_iter().enumerate() {
                r.upload_mesh(ModelId(910 + k as u32), wall(e));
            }
        }
        r.begin_frame(Color::BLACK);
        r.set_camera(&Camera3 {
            eye: Vec3::new(0.0, 2.0, -4.0),
            target: Vec3::new(0.0, 2.0, 0.0),
            fov_y: 55f32.to_radians(),
            ..Camera3::DEFAULT
        });
        r.set_light(&DEFAULT_LIGHT);
        let params = ModelParams {
            texture: entries.is_none().then_some(PICTURE),
            filter: TexFilter::Bilinear,
            double_sided: true,
            ..ModelParams::DEFAULT
        };
        // Back to front by order: every layer is shaded.
        for k in 0..LAYERS {
            let z = f32::from(LAYERS - 1 - k) * 0.05;
            let m = Mat34 {
                m: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, z]],
            };
            r.draw_model_matrix(
                ModelId(909 + scene),
                &m,
                Material::VertexLit,
                &params.with_order(k),
            );
        }
        r.end_frame();
    }

    fn paint(&mut self, host: &mut WebHost, painted: bool) {
        let bytes = host.platform.blob(BlobId::from_path("scenes/selftest-paint"));
        let Some(scene) = bytes.and_then(|b| BakedScene::parse(b).ok()) else {
            trino_platform_web::js::log("BENCH no paint scene");
            return;
        };
        let mut nodes = scene.nodes();
        let (Some(plain), Some(other)) = (nodes.next(), nodes.next()) else {
            return;
        };
        let node = if painted { other } else { plain };
        let r = &mut host.renderer;
        r.begin_frame(Color::BLACK);
        r.set_camera(&Camera3 {
            eye: Vec3::new(0.0, 0.0, -3.0),
            target: Vec3::ZERO,
            fov_y: 1.0,
            ..Camera3::DEFAULT
        });
        r.set_light(&DEFAULT_LIGHT);
        r.set_draw_mask(node.mask.map(|m| m.get()));
        let Some(model) = node.model else {
            return;
        };
        for k in 0..LAYERS {
            let z = f32::from(LAYERS - 1 - k) * 0.2;
            let m = Mat34 {
                m: [[7.0, 0.0, 0.0, 0.0], [0.0, 7.0, 0.0, 0.0], [0.0, 0.0, 1.0, z]],
            };
            r.draw_model_matrix(model, &m, Material::VertexLit, &node.params.with_order(k));
        }
        r.set_draw_mask(None);
        r.end_frame();
    }

    fn lawn(&mut self, host: &mut WebHost, scene: u32) {
        let group = GroupId::from_name("foliage");
        host.platform.load_group(group);
        let ready = host.platform.group_state(group) == LoadState::Ready;
        let r = &mut host.renderer;
        if !self.uploaded[2] {
            self.uploaded[2] = true;
            r.upload_mesh(GROUND, ground());
        }
        let eye = Vec3::new(0.0, 1.7, -29.0);
        r.begin_frame(Color::rgb(150, 185, 220));
        r.set_camera(&Camera3 {
            eye,
            target: Vec3::new(0.0, 0.6, 0.0),
            fov_y: 60f32.to_radians(),
            ..Camera3::DEFAULT
        });
        r.set_light(&DEFAULT_LIGHT);
        r.set_wind(self.time, (scene == 8).then_some(&Wind::BREEZE));
        r.draw_model_matrix(
            GROUND,
            &Mat34::IDENTITY,
            Material::VertexLit,
            &ModelParams::DEFAULT,
        );
        if scene >= 7 && ready {
            let Ok(foliage) = Foliage::parse(LAWN) else {
                trino_platform_web::js::log("BENCH bad lawn");
                return;
            };
            let q = QualitySettings::preset(self.preset.unwrap_or(QualityPreset::Medium));
            let sent = foliage.draw(r, &FoliageView::with_quality(eye, &q));
            trino_platform_web::js::trino_info("bench_plants", &sent.to_string());
        }
        r.end_frame();
    }
}

fn upload_palette(r: &mut trino_platform_web::PcRenderer) {
    let id = PaletteId::from_name("surfaces/bench");
    r.upload_palette(id, &table()).expect("a whole table");
    let layers = array_layers(SURFACES) as u32;
    for (which, mean) in [
        (PaletteArray::Color, MipAlpha::Opacity),
        (PaletteArray::Maps, MipAlpha::Linear),
    ] {
        let data: Vec<Vec<Vec<u8>>> = (0..layers)
            .map(|i| {
                let seed = i.min(SURFACES as u32 - 1) + 10 * (mean == MipAlpha::Linear) as u32;
                let mut base = noise(seed);
                if mean == MipAlpha::Opacity {
                    base.chunks_mut(4).for_each(|p| p[3] = 255);
                }
                chain(base, mean)
            })
            .collect();
        let levels: Vec<Vec<&[u8]>> = data
            .iter()
            .map(|l| l.iter().map(Vec::as_slice).collect())
            .collect();
        let refs: Vec<&[&[u8]]> = levels.iter().map(Vec::as_slice).collect();
        assert!(r.upload_palette_layers(id, which, None, &refs));
    }
    r.upload_sprite_mipmapped(PICTURE, SIDE, SIDE, &noise(5));
}

fn table() -> Vec<u8> {
    let layers = array_layers(SURFACES);
    let mut out = b"TPAL".to_vec();
    out.extend_from_slice(&[1, SURFACES as u8, layers as u8, 0]);
    out.extend_from_slice(&(SIDE as u16).to_le_bytes());
    out.extend_from_slice(&(SIDE as u16).to_le_bytes());
    for v in [2.0f32, 0.25, 1.0, 6.0, 0.0, 0.0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&[255; 16]);
    for i in 0..SURFACES {
        out.extend_from_slice(&[160, 140, 120, 0]);
        out.extend_from_slice(&1.0f32.to_le_bytes());
        out.extend_from_slice(&1.0f32.to_le_bytes());
        out.extend_from_slice(&[ENTRY_USED, i as u8, 0, 0]);
    }
    for array in [1000u32, 2000] {
        for i in 0..layers {
            out.extend_from_slice(&(array + i.min(SURFACES - 1) as u32).to_le_bytes());
        }
    }
    out
}

fn noise(seed: u32) -> Vec<u8> {
    (0..SIDE * SIDE * 4)
        .map(|i| {
            let h = (i ^ (seed << 23)).wrapping_mul(0x9E37_79B1);
            96 + (h >> 25) as u8
        })
        .collect()
}

fn chain(base: Vec<u8>, mean: MipAlpha) -> Vec<Vec<u8>> {
    let mut levels = vec![base];
    let mut side = SIDE;
    while side > 4 {
        let mut next = vec![0; (side / 2 * side / 2 * 4) as usize];
        downsample_rgba8_with(levels.last().unwrap(), side, side, &mut next, mean);
        levels.push(next);
        side /= 2;
    }
    levels
}

/// A wall over the whole picture (`None`: no palette).
fn wall(entries: Option<[u8; 3]>) -> Vec<u8> {
    const CORNERS: [[f32; 3]; 3] = [[-16.0, -4.0, 0.0], [0.0, 20.0, 0.0], [16.0, -4.0, 0.0]];
    let mut out = b"TMDL".to_vec();
    out.extend_from_slice(&3u32.to_le_bytes());
    out.extend_from_slice(&3u32.to_le_bytes());
    for v in CORNERS.as_flattened() {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for v in [0.0f32, 0.0, -1.0].repeat(3) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&[255; 12]);
    for i in [0u16, 1, 2] {
        out.extend_from_slice(&i.to_le_bytes());
    }
    out.extend_from_slice(b"TXUV");
    out.extend_from_slice(&24u32.to_le_bytes());
    for v in [-16.0f32, 4.0, 0.0, -20.0, 16.0, 4.0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    if let Some(entries) = entries {
        out.extend_from_slice(b"SURF");
        out.extend_from_slice(&20u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&PaletteId::from_name("surfaces/bench").0.to_le_bytes());
        for e in entries {
            out.extend_from_slice(&[e, 0, 255, 0]);
        }
    }
    out
}

/// The 60 m garden's ground in 4 m cells.
fn ground() -> Vec<u8> {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    for z in 0..15 {
        for x in 0..15 {
            let (x0, z0) = (x as f32 * 4.0 - 30.0, z as f32 * 4.0 - 30.0);
            let first = v.len() as u16;
            for (dx, dz) in [(0.0, 0.0), (0.0, 4.0), (4.0, 4.0), (4.0, 0.0)] {
                v.push(DynVertex::new(
                    Vec3::new(x0 + dx, 0.0, z0 + dz),
                    Vec3::new(0.0, 1.0, 0.0),
                    Color::rgb(110, 95, 60),
                ));
            }
            i.extend([0, 1, 2, 0, 2, 3].map(|k| first + k));
        }
    }
    let mesh = DynamicMesh::new(&v, &i);
    let mut out = vec![0; mesh.tmdl_len().unwrap()];
    assert_eq!(mesh.write_tmdl(&mut out), Ok(out.len()));
    out
}
