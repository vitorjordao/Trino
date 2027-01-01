//! Surfaces with maps (issue #365, ADR 0121) on the CPU, pixel by pixel: a
//! [`RefScene`] of flat panels is drawn by the renderer ([`RefScene::draw`])
//! and worked out here from the pictures themselves ([`RefScene::expect`]),
//! with the core's reference functions and none of the renderer's code.
//!
//! The panels are parallelograms seen close enough that every picture is
//! magnified: what is read is level 0, bilinear.

#![allow(dead_code)]

use std::collections::HashMap;

use trino_core::debug_view::{DebugSample, base_color};
use trino_core::layers::{self, MAX_LAYERS, Texel};
use trino_core::lit::{self, Ambient, LinearLight, LinearScene, LinearSurface};
use trino_core::math3d;
use trino_core::post;
use trino_core::render3d::{Camera3, Light};
use trino_core::surface_set as set;
use trino_core::texel_density;
use trino_core::{
    Color, DynVertex, DynamicMesh, LocalLight, Mat34, Material, ModelId, ModelParams, Renderer,
    SpriteId, Surface, Vec2, Vec3,
};
use trino_platform_pc::PcRenderer;

/// A texture as it is uploaded: level 0 alone.
#[derive(Clone)]
pub struct Picture {
    pub side: u32,
    pub rgba: Vec<u8>,
}

impl Picture {
    /// From what each texel's middle holds (0..=1), at `u` and `v` 0..1.
    pub fn of(side: u32, f: impl Fn(f32, f32) -> [f32; 4]) -> Picture {
        let mid = |i: u32| (i as f32 + 0.5) / side as f32;
        let rgba = (0..side * side)
            .flat_map(|i| f(mid(i % side), mid(i / side)))
            .map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
            .collect();
        Picture { side, rgba }
    }

    /// The normal map of a height (0..=1) standing `relief` metres over a
    /// tile `metres` wide.
    pub fn normal_of(side: u32, h: impl Fn(f32, f32) -> f32, relief: f32, metres: f32) -> Picture {
        let heights = Picture::of(side, |u, v| [h(u, v); 4]);
        // (From the heights before they are bytes, as a bake from a 16-bit
        // master would.)
        let n = side as i32;
        let mid = |i: i32| (i.rem_euclid(n) as f32 + 0.5) / side as f32;
        let at = |x: i32, y: i32| h(mid(x), mid(y));
        let span = relief / (metres / side as f32);
        let mut rgba = heights.rgba;
        for (i, px) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (i as i32 % n, i as i32 / n);
            let [r, g] = set::normal_from_height(&at, x, y, span);
            *px = [r, g, 255, 255];
        }
        Picture { side, rgba }
    }

    fn texel(&self, x: i64, y: i64) -> [f32; 4] {
        let n = self.side as i64;
        let i = ((y.rem_euclid(n) * n + x.rem_euclid(n)) * 4) as usize;
        core::array::from_fn(|c| f32::from(self.rgba[i + c]) / 255.0)
    }

    /// Bilinear, repeating.
    pub fn at(&self, uv: Vec2) -> [f32; 4] {
        let (x, y) = (uv.x * self.side as f32 - 0.5, uv.y * self.side as f32 - 0.5);
        let (fx, fy) = (x - x.floor(), y - y.floor());
        let (x, y) = (x.floor() as i64, y.floor() as i64);
        let c = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(a, b)| self.texel(x + a, y + b));
        core::array::from_fn(|k| {
            let top = c[0][k] + (c[1][k] - c[0][k]) * fx;
            let low = c[2][k] + (c[3][k] - c[2][k]) * fx;
            top + (low - top) * fy
        })
    }

    fn texel_at(&self, uv: Vec2) -> Texel {
        let [r, g, b, a] = self.at(uv);
        Texel::new(r, g, b, a)
    }
}

/// Ask Mesa's software rasterizer (CI's Linux) for the fraction a filter
/// makes: by itself it filters in bytes, and a slope taken from the height's
/// change over a pixel is then steps of 1/255 (17 levels off the reference;
/// one with this). Call it before the process's first device, with no other
/// device alive: the driver reads it once.
pub fn exact_filters() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: no driver's thread reads the environment yet, and std's own
    // reads and writes wait for each other.
    ONCE.call_once(|| unsafe { std::env::set_var("GALLIVM_PERF", "no_aos_sampling") });
}

/// A flat panel: four corners counter-clockwise from its front, and their
/// texture coordinates.
#[derive(Clone)]
pub struct Panel {
    pub model: ModelId,
    pub p: [Vec3; 4],
    pub uv: [Vec2; 4],
    pub base: SpriteId,
    pub surface: Surface,
    /// Its gloss, metal, tint and emissive.
    pub params: ModelParams,
}

impl Panel {
    pub fn normal(&self) -> Vec3 {
        (self.p[1] - self.p[0])
            .cross(self.p[2] - self.p[0])
            .normalized()
    }

    /// What it is drawn with this frame.
    pub fn params_in(&self, r: &mut PcRenderer) -> ModelParams {
        let given = ModelParams {
            texture: Some(self.base),
            ..self.params
        };
        self.surface.over(r, &given)
    }

    /// Where the ray from `o` along `d` meets it: how far, and its texture
    /// coordinate.
    fn hit(&self, o: Vec3, d: Vec3) -> Option<(f32, Vec2)> {
        let n = self.normal();
        let dn = d.dot(n);
        if dn > -1e-7 {
            return None;
        }
        let t = (self.p[0] - o).dot(n) / dn;
        let q = o + d * t - self.p[0];
        let (a, b) = (self.p[1] - self.p[0], self.p[3] - self.p[0]);
        // Any parallelogram: solved in its two edges.
        let (aa, ab, bb) = (a.dot(a), a.dot(b), b.dot(b));
        let (qa, qb) = (q.dot(a), q.dot(b));
        let det = aa * bb - ab * ab;
        let (s, r) = ((qa * bb - qb * ab) / det, (qb * aa - qa * ab) / det);
        let inside = t > 0.0 && (0.0..=1.0).contains(&s) && (0.0..=1.0).contains(&r);
        let (ua, ub) = (self.uv[1] - self.uv[0], self.uv[3] - self.uv[0]);
        let mix = |o: f32, a: f32, b: f32| o + a * s + b * r;
        let uv = Vec2::new(mix(self.uv[0].x, ua.x, ub.x), mix(self.uv[0].y, ua.y, ub.y));
        inside.then_some((t, uv))
    }
}

/// The panels as one model, six indices each.
pub fn blob_of(panels: &[Panel]) -> Vec<u8> {
    let (mut verts, mut indices) = (Vec::new(), Vec::new());
    for p in panels {
        let first = verts.len() as u16;
        verts.extend((0..4).map(|k| DynVertex {
            uv: p.uv[k],
            ..DynVertex::new(p.p[k], p.normal(), Color::WHITE)
        }));
        indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
    }
    let mesh = DynamicMesh::new(&verts, &indices).textured(panels[0].base);
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut blob).unwrap();
    blob
}

/// Panels, their pictures and their light.
pub struct RefScene {
    pub camera: Camera3,
    pub light: Light,
    /// The linear tier's lighting, or `None` for the base one.
    pub linear: Option<LinearLight>,
    pub lamps: Vec<LocalLight>,
    pub panels: Vec<Panel>,
    pub pictures: HashMap<SpriteId, Picture>,
}

/// What a ray finds.
#[derive(Clone, Copy)]
struct Hit {
    panel: usize,
    world: Vec3,
    uv: Vec2,
}

/// What a pixel is made of, before any light.
struct Made {
    at: Hit,
    /// The direction under every slope on it.
    normal: Vec3,
    /// The color under the layers, and the detail layer's.
    texel: Vec3,
    detail: Vec3,
    shaded: set::Shaded,
    has_orm: bool,
}

fn vec3(c: [f32; 3]) -> Vec3 {
    Vec3::new(c[0], c[1], c[2])
}

fn mul(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(a.x * b.x, a.y * b.y, a.z * b.z)
}

fn decoded(v: Vec3) -> Vec3 {
    vec3([v.x, v.y, v.z].map(post::decode))
}

fn rgb(c: Color) -> Vec3 {
    vec3([c.r, c.g, c.b].map(|v| f32::from(v) / 255.0))
}

impl RefScene {
    pub fn upload(&self, r: &mut PcRenderer) {
        for (id, p) in &self.pictures {
            r.upload_sprite(*id, p.side, p.side, &p.rgba);
        }
        for p in &self.panels {
            r.upload_mesh(p.model, blob_of(std::slice::from_ref(p)));
        }
    }

    /// The renderer's frame (after [`upload`](Self::upload)).
    pub fn draw(&self, r: &mut PcRenderer) -> Vec<u8> {
        self.draw_by(r, |r| {
            for p in &self.panels {
                let params = p.params_in(r);
                r.draw_model_matrix(p.model, &Mat34::IDENTITY, Material::VertexLit, &params);
            }
        })
    }

    /// Set the camera and the lights.
    pub fn light(&self, r: &mut PcRenderer) {
        r.set_camera(&self.camera);
        r.set_light(&self.light);
        r.set_local_lights(&self.lamps);
        r.set_linear_light(self.linear.as_ref());
    }

    /// The frame `draws` makes of this camera and light.
    pub fn draw_by(&self, r: &mut PcRenderer, draws: impl FnOnce(&mut PcRenderer)) -> Vec<u8> {
        r.begin_frame(Color::rgb(12, 20, 40));
        self.light(r);
        draws(r);
        r.end_frame();
        r.read_offscreen()
    }

    fn hit(&self, (w, h): (u32, u32), x: u32, y: u32) -> Option<Hit> {
        let view = self.camera.view().m;
        let axis = |i: usize| Vec3::new(view[i][0], view[i][1], view[i][2]);
        let half = self.camera.fov_y * 0.5;
        // The renderer's own focal length: the core's sine and cosine.
        let focal = math3d::cos(half) / math3d::sin(half) * h as f32 * 0.5;
        let d = axis(0) * ((x as f32 + 0.5 - w as f32 * 0.5) / focal)
            + axis(1) * (-(y as f32 + 0.5 - h as f32 * 0.5) / focal)
            + axis(2);
        let hits = self.panels.iter().enumerate();
        let hits = hits.filter_map(|(i, p)| p.hit(self.camera.eye, d).map(|(t, uv)| (i, t, uv)));
        let (panel, t, uv) = hits.min_by(|a, b| a.1.total_cmp(&b.1))?;
        Some(Hit {
            panel,
            world: self.camera.eye + d * t,
            uv,
        })
    }

    fn read(&self, id: SpriteId, uv: Vec2) -> Option<Texel> {
        self.pictures.get(&id).map(|p| p.texel_at(uv))
    }

    /// The color under the layers and the height that tilts the light, in
    /// metres.
    fn layered(&self, p: &Panel, uv: Vec2) -> (Texel, f32) {
        let base = self.read(p.base, uv).expect("the base's picture");
        let m = &p.surface.maps;
        let Some(l) = &p.surface.layers else {
            let own = m.normal == set::NO_MAP && m.relief_mm > 0;
            let h = own.then(|| self.read(m.height, uv)).flatten();
            return (base, h.map_or(0.0, |h| h.rgb[0]) * m.relief());
        };
        let scale = 256.0 / l.mask_scale_256 as f32;
        let control = self.read(l.mask, Vec2::new(uv.x / scale, uv.y / scale));
        let untiled = self.read(p.base, layers::SurfaceLayers::untile_uv(uv));
        let none = Texel::new(0.0, 0.0, 0.0, 0.0);
        let texels: [Texel; MAX_LAYERS] = core::array::from_fn(|i| {
            l.layers[i]
                .as_ref()
                .and_then(|s| self.read(s.sprite, s.uv(uv)))
                .unwrap_or(none)
        });
        let got = layers::shade(
            l,
            base,
            untiled.unwrap_or(none),
            control.unwrap_or(none),
            texels,
        );
        let [r, g, b] = got.rgb;
        (Texel::new(r, g, b, base.a), got.height * l.relief())
    }

    /// What pixel (`x`, `y`) of a `size` frame shows, in the frame's own
    /// values (0..=1), or `None` where the two by two pixels around it (what
    /// the GPU takes its rates of change from) don't all see one panel.
    pub fn expect(&self, size: (u32, u32), at: (u32, u32)) -> Option<[f32; 3]> {
        let m = self.made(size, at)?;
        let p = &self.panels[m.at.panel];
        Some(match &self.linear {
            Some(l) => {
                let texel = mul(decoded(m.texel), decoded(m.detail));
                self.linear_pixel(l, p, &m.at, m.normal, texel, &m.shaded)
            }
            None => {
                let texel = mul(m.texel, m.detail);
                let n = p.normal();
                self.base_pixel(p, &m.at, n, m.normal, texel, &m.shaded, m.has_orm)
            }
        })
    }

    /// Which panel pixel (`x`, `y`) sees, the first two of a scene told
    /// apart.
    pub fn panel_at(&self, size: (u32, u32), (x, y): (u32, u32)) -> Option<u8> {
        Some(self.hit(size, x, y)?.panel as u8)
    }

    /// The alpha of the base's picture there.
    pub fn alpha(&self, size: (u32, u32), (x, y): (u32, u32)) -> Option<f32> {
        let at = self.hit(size, x, y)?;
        Some(self.read(self.panels[at.panel].base, at.uv)?.a)
    }

    /// What a debug view (ADR 0119) finds there.
    pub fn sample(&self, size: (u32, u32), at: (u32, u32)) -> Option<DebugSample> {
        let m = self.made(size, at)?;
        let p = &self.panels[m.at.panel];
        let list = |v: Vec3| [v.x, v.y, v.z];
        let factors = [list(rgb(p.params.tint)), list(m.texel), list(m.detail)];
        let front = (self.camera.target - self.camera.eye).normalized();
        let control = p.surface.layers.as_ref().map(|l| {
            let k = l.mask_scale_256 as f32 / 256.0;
            self.read(l.mask, Vec2::new(m.at.uv.x * k, m.at.uv.y * k))
                .expect("a control")
                .rgb
        });
        Some(DebugSample {
            base: base_color(&factors, self.linear.is_some()),
            normal: m.normal,
            view_z: (m.at.world - self.camera.eye).dot(front),
            gloss: m.shaded.gloss,
            metal: m.shaded.metal,
            occlusion: m.shaded.occlusion,
            masks: control.unwrap_or([1.0; 3]),
            // The base texture's, over the panel's own corners (the other
            // triangle of a parallelogram has the same).
            texels_per_m: self.pictures.get(&p.base).and_then(|tex| {
                let three = [p.p[0], p.p[1], p.p[2]];
                let uv = [p.uv[0], p.uv[1], p.uv[2]];
                let size = (tex.side, tex.side);
                texel_density::triangle(three, uv, size).map(|d| d.px_per_m)
            }),
            ..DebugSample::default()
        })
    }

    fn made(&self, size: (u32, u32), (x, y): (u32, u32)) -> Option<Made> {
        let at = self.hit(size, x, y)?;
        let same = |h: &Hit| h.panel == at.panel;
        // One step to the right and one down, within the block of four.
        let (left, top) = (x & !1, y & !1);
        let block = |x, y| self.hit(size, x, y).filter(same);
        let (x0, x1) = (block(left, y)?, block(left + 1, y)?);
        let (y0, y1) = (block(x, top)?, block(x, top + 1)?);
        block(left + 1, top + 1).and(block(left, top))?;
        let p = &self.panels[at.panel];
        let n = p.normal();
        let maps = &p.surface.maps;

        let (dpx, dpy) = (x1.world - x0.world, y1.world - y0.world);
        let frame = set::frame_from(dpx, dpy, x1.uv - x0.uv, y1.uv - y0.uv, n);
        let height = |h: &Hit| self.layered(p, h.uv).1;
        let mut slopes = vec![set::height_gradient(
            dpx,
            dpy,
            height(&x1) - height(&x0),
            height(&y1) - height(&y0),
            n,
        )];
        if let Some(t) = self.read(maps.normal, at.uv) {
            let rg = [t.rgb[0], t.rgb[1]];
            slopes.push(set::normal_gradient(rg, maps.normal_scale(), &frame));
        }
        let nr = set::normal(n, &slopes);
        let orm = self.read(maps.orm, at.uv).map(|t| t.rgb);
        let shaded = set::shaded(maps, orm, p.params.gloss, p.params.metal);
        let (texel, _) = self.layered(p, at.uv);
        let detail = p.surface.detail.or(p.params.detail).map_or(Vec3::ONE, |d| {
            let k = f32::from(1u16 << d.scale_log2);
            let uv = Vec2::new(at.uv.x * k, at.uv.y * k);
            vec3(self.read(d.sprite, uv).expect("a detail").rgb)
        });
        Some(Made {
            at,
            normal: nr,
            texel: vec3(texel.rgb),
            detail,
            shaded,
            has_orm: orm.is_some(),
        })
    }

    fn linear_pixel(
        &self,
        linear: &LinearLight,
        p: &Panel,
        at: &Hit,
        nr: Vec3,
        texel: Vec3,
        s: &set::Shaded,
    ) -> [f32; 3] {
        let surface = LinearSurface {
            pos: at.world,
            normal: nr,
            albedo: mul(texel, lit::linear(p.params.tint)),
            emissive: mul(
                lit::emission(p.params.emissive, p.params.emissive_strength),
                texel,
            ),
            gloss: s.gloss,
            metal: s.metal,
        };
        let shade = |linear: &LinearLight| {
            let scene = LinearScene {
                linear,
                sun_dir: self.light.dir,
                locals: &self.lamps,
                wetness: 0.0,
                eye: self.camera.eye,
            };
            lit::shade_linear(&surface, &scene, 1.0)
        };
        // Occlusion is over the light that comes from everywhere: what is
        // left of the whole without it is the sun's and the lamps'.
        let mut direct = *linear;
        direct.ambient = Ambient::Flat(Vec3::ZERO);
        direct.reflection.sky = Vec3::ZERO;
        direct.reflection.horizon = Vec3::ZERO;
        direct.reflection.ground = Vec3::ZERO;
        let (all, direct) = (shade(linear), shade(&direct));
        let c = direct + (all - direct) * s.occlusion;
        // (Not `lit::display`, which rounds to bytes.)
        [c.x, c.y, c.z].map(|v| post::encode(v.clamp(0.0, 1.0)))
    }

    /// The base tier: what the vertices hold, then what the pixel's own
    /// surface makes of it.
    #[allow(clippy::too_many_arguments)]
    fn base_pixel(
        &self,
        p: &Panel,
        at: &Hit,
        n: Vec3,
        nr: Vec3,
        texel: Vec3,
        s: &set::Shaded,
        has_orm: bool,
    ) -> [f32; 3] {
        let l = &self.light;
        let to_sun = l.dir.normalized() * -1.0;
        // With an occlusion / roughness / metalness map the vertices are lit
        // as if nothing was metal, and the pixel takes the metal's share off.
        let keeps = if has_orm { 1.0 } else { 1.0 - s.metal };
        let sun = (1.0 - l.ambient) * n.dot(to_sun).max(0.0) * keeps;
        let vertex = rgb(l.ambient_color) * l.ambient + rgb(l.color) * sun;
        let tint = rgb(p.params.tint);
        let lit = mul(mul(tint, vertex), texel);
        // Of the vertices' light, how much was ambient once a metal gave up
        // its share of the sun.
        let amb = l.ambient / (l.ambient + (1.0 - l.ambient) * keeps);
        let sun_left = if has_orm { 1.0 - s.metal } else { 1.0 };
        let gain = set::base_gain(n, nr, to_sun, amb, s.occlusion, sun_left);
        let albedo = mul(tint, texel);
        let shine = Vec3::ONE + (albedo - Vec3::ONE) * s.metal;
        let eye = (self.camera.eye - at.world).normalized();
        let mut c = lit * gain;
        if s.gloss > 0.0 && nr.dot(to_sun) > 0.0 {
            let k = lit::specular(nr, to_sun, eye, s.gloss) * (1.0 - l.ambient);
            c += mul(rgb(l.color), shine) * k;
        }
        for lamp in &self.lamps {
            let to = lamp.pos - at.world;
            let d2 = to.dot(to);
            if d2 >= lamp.radius * lamp.radius {
                continue;
            }
            let k = 1.0 - d2 / (lamp.radius * lamp.radius);
            let from = to.normalized();
            let ndl = nr.dot(from).max(0.0);
            let color = rgb(lamp.color) * (lamp.intensity * k * k);
            c += mul(albedo * (1.0 - s.metal), color) * ndl;
            if s.gloss > 0.0 && ndl > 0.0 {
                c += mul(color, shine) * lit::specular(nr, from, eye, s.gloss);
            }
        }
        [c.x, c.y, c.z].map(|v| v.clamp(0.0, 1.0))
    }
}

/// How far a frame is from what its scene should show.
#[derive(Debug, Default, Clone, Copy)]
pub struct Off {
    /// Pixels compared.
    pub pixels: usize,
    /// The largest difference of a channel, of 255.
    pub worst: f32,
    /// Where.
    pub at: (u32, u32),
    /// Pixels with a channel more than 2/255 off.
    pub over: usize,
    pub mean: f32,
}

/// Every `step`th pixel of the frame against the reference, rounded to a byte
/// as the frame is.
pub fn compare(scene: &RefScene, size: (u32, u32), frame: &[u8], step: u32) -> Off {
    let mut off = Off::default();
    let mut sum = 0.0;
    for y in (1..size.1 - 1).step_by(step as usize) {
        for x in (1..size.0 - 1).step_by(step as usize) {
            let Some(want) = scene.expect(size, (x, y)) else {
                continue;
            };
            let i = ((y * size.0 + x) * 4) as usize;
            let d = (0..3)
                .map(|c| (f32::from(frame[i + c]) - (want[c] * 255.0).round()).abs())
                .fold(0.0, f32::max);
            off.pixels += 1;
            sum += d;
            off.over += (d > 2.0) as usize;
            if d > off.worst {
                (off.worst, off.at) = (d, (x, y));
            }
        }
    }
    off.mean = sum / off.pixels.max(1) as f32;
    off
}
