//! The per-pixel lighting tier's light table (`LightTier::PerPixel`, the
//! native profile): every distinct lighting state of a frame (global
//! light, local lights, wetness, eye) becomes one *set* in a uniform
//! buffer, and each lit vertex names its set. Pure code: the layout is
//! unit-tested without a GPU.

use trino_core::render3d::{Camera3, Light};
use trino_core::{LightKind, LocalLight, MAX_LOCAL_LIGHTS, Vec3};

/// Light sets per frame: what a WebGL2 uniform block holds (16 KB). It must
/// match the shaders' `array<LightSet, 29>`, and a draw names its set with
/// five bits. A draw of one more state gets no set ([`LightSets::index`]).
pub const MAX_SETS: usize = 16 * 1024 / SET_BYTES;

/// One local light. Must match `shaders.wgsl` (`GpuLight`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GpuLight {
    /// World position, radius.
    pub pos_radius: [f32; 4],
    /// `color × intensity` (0..1 per channel at intensity 1), `w` = 1 for
    /// a spot.
    pub color_spot: [f32; 4],
    /// Spot axis (unit, world), `cos` of the outer half-angle.
    pub dir_cos: [f32; 4],
    /// `1 / (cos inner - cos outer)`, then the linear tier's shadow map of
    /// this light + 1 (0: none, always in this tier).
    pub cone: [f32; 4],
}

/// One lighting state. Must match `shaders.wgsl` (`LightSet`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GpuSet {
    /// Direction the global light travels (unit), ambient.
    pub sun_dir: [f32; 4],
    /// Global light color (0..1), wetness.
    pub sun_color: [f32; 4],
    /// Camera position (world), number of local lights.
    pub eye: [f32; 4],
    pub lights: [GpuLight; MAX_LOCAL_LIGHTS],
}

pub const SET_BYTES: usize = core::mem::size_of::<GpuSet>();

/// What makes two lit draws share a set.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SetKey {
    pub eye: Vec3,
    pub light: Light,
    pub locals: trino_core::LightList,
    pub wetness: f32,
}

impl SetKey {
    pub fn new(
        camera: &Camera3,
        light: &Light,
        locals: &trino_core::LightList,
        wetness: f32,
    ) -> Self {
        SetKey {
            eye: camera.eye,
            light: *light,
            locals: *locals,
            wetness,
        }
    }

    pub fn gpu(&self) -> GpuSet {
        let d = self.light.dir.normalized();
        let c = |v: u8| v as f32 / 255.0;
        let mut lights = [GpuLight::zeroed(); MAX_LOCAL_LIGHTS];
        for (g, l) in lights.iter_mut().zip(self.locals.as_slice()) {
            *g = gpu_light(l);
        }
        GpuSet {
            sun_dir: [d.x, d.y, d.z, self.light.ambient],
            sun_color: [
                c(self.light.color.r),
                c(self.light.color.g),
                c(self.light.color.b),
                self.wetness.clamp(0.0, 1.0),
            ],
            eye: [
                self.eye.x,
                self.eye.y,
                self.eye.z,
                self.locals.as_slice().len() as f32,
            ],
            lights,
        }
    }
}

use bytemuck::Zeroable;

fn gpu_light(l: &LocalLight) -> GpuLight {
    let k = l.intensity / 255.0;
    let (spot, dir, co, inv) = match l.kind {
        LightKind::Point => (0.0, Vec3::ZERO, 0.0, 0.0),
        LightKind::Spot { dir, inner, outer } => {
            let (co, inv) = trino_core::light::spot_cone(inner, outer);
            (1.0, dir.normalized(), co, inv)
        }
    };
    GpuLight {
        pos_radius: [l.pos.x, l.pos.y, l.pos.z, l.radius.max(0.0)],
        color_spot: [
            l.color.r as f32 * k,
            l.color.g as f32 * k,
            l.color.b as f32 * k,
            spot,
        ],
        dir_cos: [dir.x, dir.y, dir.z, co],
        cone: [inv, 0.0, 0.0, 0.0],
    }
}

/// The local lights that reach a draw, one bit each: its bounding sphere
/// (world space) within a light's radius. A mesh without bounds: all.
/// Only these draws need the lit pipeline, and the shader skips the rest.
pub fn reach_mask(
    mesh: &trino_core::Mesh,
    model: &trino_core::Mat34,
    lights: &[LocalLight],
) -> u32 {
    let Some((c, r)) = mesh.bounds() else {
        return (1u32 << lights.len()) - 1;
    };
    let wc = model.transform_point(c);
    let s = model.axis_scales_sq();
    let rs = r * s.x.max(s.y).max(s.z).sqrt();
    lights.iter().enumerate().fold(0, |m, (i, l)| {
        let d = l.pos - wc;
        let reach = l.radius + rs;
        if d.dot(d) < reach * reach {
            m | 1 << i
        } else {
            m
        }
    })
}

/// A frame's light sets.
#[derive(Default)]
pub struct LightSets {
    keys: Vec<SetKey>,
    /// The game was told that a frame passed [`MAX_SETS`] (once a run).
    warned: bool,
}

impl LightSets {
    pub fn clear(&mut self) {
        self.keys.clear();
    }

    /// The set index for `key`: the set it already has (a game that
    /// switches between two lighting states shares two sets), a new one
    /// otherwise. `None` once [`MAX_SETS`] others are in use, never another
    /// state's set: the draw then goes without the per-pixel light, lit per
    /// vertex by its own `Light`. The caller counts it; it is said once.
    pub fn index(&mut self, key: SetKey) -> Option<u32> {
        if let Some(i) = self.keys.iter().position(|k| *k == key) {
            return Some(i as u32);
        }
        if self.keys.len() == MAX_SETS {
            if !self.warned {
                self.warned = true;
                eprintln!(
                    "[trino] lights: more than {MAX_SETS} lighting states in a frame; the draws \
                     past them are lit per vertex by their own light, without lamps, gloss, \
                     wetness or relief. A state is a camera, a light, a lamp list and a wetness."
                );
            }
            return None;
        }
        self.keys.push(key);
        Some(self.keys.len() as u32 - 1)
    }

    /// The start of the uniform buffer: the sets in use.
    pub fn bytes(&self) -> Vec<u8> {
        let sets: Vec<GpuSet> = self.keys.iter().map(SetKey::gpu).collect();
        bytemuck::cast_slice(&sets).to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::Color;
    use trino_core::render3d::DEFAULT_LIGHT;

    #[test]
    fn layout_matches_the_shader() {
        assert_eq!(core::mem::size_of::<GpuLight>(), 64);
        assert_eq!(SET_BYTES, 48 + 64 * MAX_LOCAL_LIGHTS);
        assert_eq!(core::mem::offset_of!(GpuSet, lights), 48);
        // WebGL2 promises a uniform block of 16 KB; five bits name a set.
        const { assert!(SET_BYTES * MAX_SETS <= 16 * 1024 && MAX_SETS <= 32) };
        let table = format!("sets: array<LightSet, {MAX_SETS}>");
        for wgsl in [
            include_str!("shaders.wgsl"),
            include_str!("shaders_tnl_lit.wgsl"),
        ] {
            assert!(wgsl.contains(&table), "{table}");
        }
    }

    #[test]
    fn same_state_shares_a_set_and_the_table_caps() {
        let cam = Camera3::default();
        let mut locals = trino_core::LightList::EMPTY;
        let mut sets = LightSets::default();
        let k0 = SetKey::new(&cam, &DEFAULT_LIGHT, &locals, 0.0);
        assert_eq!(sets.index(k0), Some(0));
        assert_eq!(sets.index(k0), Some(0));
        locals.set(
            &[LocalLight::point(Vec3::ONE, Color::rgb(255, 0, 0), 3.0).with_intensity(2.0)],
            8,
        );
        let k1 = SetKey::new(&cam, &DEFAULT_LIGHT, &locals, 0.5);
        assert_eq!(sets.index(k1), Some(1));
        // Back and forth between two states: still two sets.
        assert_eq!(sets.index(k0), Some(0));
        assert_eq!(sets.index(k1), Some(1));
        let g = k1.gpu();
        assert_eq!(g.eye[3], 1.0);
        assert_eq!(g.sun_color[3], 0.5);
        assert_eq!(g.lights[0].pos_radius, [1.0, 1.0, 1.0, 3.0]);
        assert_eq!(g.lights[0].color_spot, [2.0, 0.0, 0.0, 0.0]);
        assert_eq!(sets.bytes().len(), SET_BYTES * 2);
        let wet = |i: usize| SetKey::new(&cam, &DEFAULT_LIGHT, &locals, i as f32 / 1000.0);
        for i in 2..MAX_SETS {
            assert_eq!(sets.index(wet(i)), Some(i as u32));
        }
        // Full: a new state gets none, a known one keeps its own.
        assert_eq!(sets.index(wet(MAX_SETS)), None);
        assert_eq!(sets.index(wet(MAX_SETS - 1)), Some(MAX_SETS as u32 - 1));
        assert_eq!(sets.index(k0), Some(0));
        assert_eq!(sets.bytes().len(), SET_BYTES * MAX_SETS);
    }
}
