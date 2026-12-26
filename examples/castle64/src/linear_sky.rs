//! The `linear sky` step (issue #299, ADR 0089): one frame of the
//! linear-light tier with a sky mirrored by table, an ambient with a horizon
//! of its own, a cone faded by the ramp squared and a pane that receives the
//! sun's shadow. The core works out what each probe shows. The PC and the
//! browsers draw it and keep it as a golden (`linear_sky.png`); the consoles
//! have no such tier and compile none of it.

use trino_core::lit::{
    self, Ambient, ConeFade, LinearLight, LinearScene, LinearSurface, Reflection, SkyTable,
};
use trino_core::render3d::{Camera3, Light};
use trino_core::{
    Caps, Color, DEFAULT_LIGHT, DynVertex, DynamicMesh, LocalLight, Mat34, ModelParams, Renderer,
    ShadowCast, ShadowSettings, Vec2, Vec3, math3d,
};

const CAMERA: Camera3 = Camera3 {
    eye: Vec3::new(0.0, 0.0, -9.0),
    target: Vec3::ZERO,
    fov_y: 0.8,
    ..Camera3::DEFAULT
};
/// Level, from the camera's right: what it casts keeps its height.
const SUN: Light = Light {
    dir: Vec3::new(-0.6, 0.0, 0.8),
    ..DEFAULT_LIGHT
};
const NONE: Vec3 = Vec3::ZERO;
const TOWARD: Vec3 = Vec3::new(0.0, 0.0, -1.0);
/// The metal balls, by gloss, above; the matte one below, at the left.
const BALLS: [(f32, u8); 3] = [(-3.0, 255), (0.0, 153), (3.0, 51)];
const ABOVE: f32 = 1.6;
const BELOW: f32 = -1.6;
const RADIUS: f32 = 1.2;
const WALL: f32 = 0.0;
const LAMP: LocalLight = LocalLight::spot(
    Vec3::new(WALL, BELOW, -2.0),
    Vec3::new(0.0, 0.0, 1.0),
    0.1,
    0.6,
    Color::rgb(255, 220, 170),
    5.0,
);
/// The two panes before the last wall: one as ever, one that receives.
const PANES: [(f32, bool); 2] = [(2.4, false), (3.6, true)];
const PANE: Color = Color::rgba(90, 160, 220, 150);

/// A bright band at the horizon under a blue sky, over a dark ground.
fn sky(y: f32) -> Vec3 {
    let (far, thin) = if y > 0.0 {
        (Vec3::new(0.08, 0.16, 0.42), 0.25)
    } else {
        (Vec3::new(0.05, 0.04, 0.03), 0.10)
    };
    let k = (1.0 - (if y < 0.0 { -y } else { y }) / thin).max(0.0);
    far + (Vec3::new(1.0, 0.8, 0.5) - far) * (k * k)
}

const DARK: LinearLight = LinearLight {
    sun: NONE,
    ambient: Ambient::Flat(Vec3::new(0.06, 0.06, 0.06)),
    ..LinearLight::DEFAULT
};
/// The balls' (its table is the frame's to name).
const MIRRORED: LinearLight = LinearLight {
    reflection: Reflection {
        // What shows where the table is lost.
        sky: Vec3::new(0.9, 0.0, 0.9),
        horizon: Vec3::new(0.9, 0.0, 0.9),
        ground: Vec3::new(0.9, 0.0, 0.9),
        strength: 1.0,
        grazing: 0.0,
    },
    ..DARK
};
const HORIZON: LinearLight = LinearLight {
    ambient: Ambient::Trilight {
        sky: Vec3::new(0.10, 0.22, 0.60),
        equator: Vec3::new(0.75, 0.45, 0.15),
        ground: Vec3::new(0.05, 0.16, 0.06),
    },
    ..DARK
};
const CONE: LinearLight = LinearLight {
    cone: ConeFade::Squared,
    ..DARK
};
const SUNLIT: LinearLight = LinearLight {
    sun: Vec3::new(0.9, 0.85, 0.7),
    ..DARK
};

const RINGS: usize = 24;
const TURNS: usize = 48;

/// A ball of radius 1.
fn ball(verts: &mut [DynVertex; (RINGS + 1) * (TURNS + 1)], idx: &mut [u16; RINGS * TURNS * 6]) {
    use core::f32::consts::{PI, TAU};
    for (i, v) in verts.iter_mut().enumerate() {
        let (ring, turn) = (i / (TURNS + 1), i % (TURNS + 1));
        let (a, b) = (
            PI * ring as f32 / RINGS as f32,
            TAU * turn as f32 / TURNS as f32,
        );
        let across = math3d::sin(a);
        let n = Vec3::new(
            across * math3d::cos(b),
            math3d::cos(a),
            across * math3d::sin(b),
        );
        let n = n.normalized();
        *v = DynVertex::new(n, n, Color::WHITE);
    }
    for (i, q) in idx.as_chunks_mut::<6>().0.iter_mut().enumerate() {
        let a = (i / TURNS * (TURNS + 1) + i % TURNS) as u16;
        let b = a + TURNS as u16 + 1;
        *q = [a, a + 1, b, a + 1, b + 1, b];
    }
}

/// One frame of the step, for a caller that reads it back itself.
pub fn linear_sky_frame(renderer: &mut dyn Renderer) {
    let mut verts = [DynVertex::new(NONE, TOWARD, Color::WHITE); (RINGS + 1) * (TURNS + 1)];
    let mut idx = [0; RINGS * TURNS * 6];
    ball(&mut verts, &mut idx);
    let ball = DynamicMesh::new(&verts, &idx);
    let quad = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .map(|(x, y)| DynVertex::new(Vec3::new(x, y, 0.0), TOWARD, Color::WHITE));
    let quad = DynamicMesh::new(&quad, &[0, 2, 1, 0, 3, 2]);
    let at = |scale: Vec3, at: Vec3| Mat34::from_rotation_scale_translation(NONE, scale, at);
    let round = |x, y| at(Vec3::ONE * RADIUS, Vec3::new(x, y, 0.0));
    let plain = ModelParams {
        double_sided: true,
        ..ModelParams::DEFAULT
    };

    renderer.begin_frame(Color::BLACK);
    renderer.set_camera(&CAMERA);
    renderer.set_light(&SUN);
    renderer.set_shadows(Some(&ShadowSettings {
        distance: 40.0,
        softness: 0,
        ..ShadowSettings::DEFAULT
    }));
    // One of another color on each side of it in the renderer's texture:
    // neither may show.
    let other = |x: f32, z: f32| SkyTable::bake(&|_| Vec3::new(x, 0.0, z));
    renderer.push_sky(&other(9.0, 0.0));
    let table = renderer.push_sky(&SkyTable::bake(&sky));
    renderer.push_sky(&other(0.0, 9.0));
    renderer.set_linear_light(Some(&LinearLight {
        sky_table: table,
        ..MIRRORED
    }));
    for (x, gloss) in BALLS {
        let metal = ModelParams {
            gloss,
            metal: 255,
            ..plain
        };
        renderer.draw_mesh(&ball, &round(x, ABOVE), &metal);
    }
    renderer.set_linear_light(Some(&HORIZON));
    renderer.draw_mesh(&ball, &round(-3.0, BELOW), &plain);
    renderer.set_local_lights(&[LAMP]);
    renderer.set_linear_light(Some(&CONE));
    let size = Vec3::new(1.3, 1.3, 1.0);
    renderer.draw_mesh(&quad, &at(size, Vec3::new(WALL, BELOW, 0.0)), &plain);
    renderer.set_local_lights(&[]);
    renderer.set_linear_light(Some(&SUNLIT));
    let size = Vec3::new(1.3, 1.3, 1.0);
    renderer.draw_mesh(&quad, &at(size, Vec3::new(3.0, BELOW, 0.4)), &plain);
    // The caster, toward the sun and out of the picture: over the upper half.
    let caster = ModelParams {
        shadow: ShadowCast::Mesh,
        ..plain
    };
    let size = Vec3::new(2.4, 0.7, 1.0);
    let up = Vec3::new(3.0 + 3.0, BELOW + 0.7, -4.0);
    renderer.draw_mesh(&quad, &at(size, up), &caster);
    for (x, receives) in PANES {
        renderer.set_translucent_shadows(receives);
        let pane = ModelParams {
            tint: PANE,
            ..plain
        };
        let size = Vec3::new(0.45, 1.1, 1.0);
        renderer.draw_mesh(&quad, &at(size, Vec3::new(x, BELOW, 0.0)), &pane);
    }
    renderer.set_translucent_shadows(false);
    renderer.end_frame();
}

/// The step: `Ok(false)` where nothing is read back, or the target has no
/// linear light.
pub fn linear_sky(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    if !caps.linear_light {
        return Ok(false);
    }
    linear_sky_frame(renderer);
    let size = (caps.screen_width.into(), caps.screen_height.into());
    check_linear_sky(&caps, size, |x, y| renderer.read_pixel(x, y))
}

/// The core's light at a point, `visible` of the sun reaching it.
fn light(
    linear: &LinearLight,
    pos: Vec3,
    normal: Vec3,
    (albedo, gloss, metal): (Color, u8, f32),
    visible: f32,
    table: Option<&SkyTable>,
) -> Vec3 {
    let surface = LinearSurface {
        pos,
        normal,
        albedo: lit::linear(albedo),
        emissive: NONE,
        gloss: gloss as f32 / 255.0,
        metal,
    };
    let scene = LinearScene {
        linear,
        sun_dir: SUN.dir,
        locals: &[LAMP],
        wetness: 0.0,
        eye: CAMERA.eye,
    };
    lit::shade_linear_sky(&surface, &scene, visible, &|_| 1.0, table)
}

/// The pixels of a [`linear_sky_frame`] drawn at `size`, `read` giving them:
/// `Ok(false)` where it can't, or the target has no such tier.
pub fn check_linear_sky(
    caps: &Caps,
    size: (u32, u32),
    mut read: impl FnMut(u32, u32) -> Option<Color>,
) -> Result<bool, &'static str> {
    if !caps.linear_light {
        return Ok(false);
    }
    let screen = Vec2::new(size.0 as f32, size.1 as f32);
    // `Ok(false)`: no pixel. `off`: how far a channel may be.
    let mut probe = |pos: Vec3, want: Vec3, off: u8, why: &'static str| {
        let at = CAMERA.world_to_screen(pos, screen);
        let Some(got) = at.and_then(|p| read(p.x as u32, p.y as u32)) else {
            return Ok(false);
        };
        let want = lit::display(want);
        let far = |a: u8, b: u8| a.abs_diff(b) > off;
        if far(got.r, want.r) || far(got.g, want.g) || far(got.b, want.b) {
            return Err(why);
        }
        Ok(true)
    };
    let table = SkyTable::bake(&sky);
    // Normals a little to the side, down to where the band shows and up.
    let tilts = [(0.2, 0.0), (0.3, 0.25), (-0.3, 0.45), (0.0, -0.35)];
    let on = |x: f32, y: f32, (nx, ny): (f32, f32)| {
        let n = Vec3::new(nx, ny, -math3d::sqrt(1.0 - nx * nx - ny * ny));
        (n, Vec3::new(x, y, 0.0) + n * RADIUS)
    };
    for (x, gloss) in BALLS {
        for tilt in tilts {
            let (n, pos) = on(x, ABOVE, tilt);
            let metal = (Color::WHITE, gloss, 1.0);
            let want = light(&MIRRORED, pos, n, metal, 0.0, Some(&table));
            let why = "linear sky: a metal ball doesn't show the table";
            if !probe(pos, want, 6, why)? {
                return Ok(false);
            }
        }
    }
    let matte = (Color::WHITE, 0, 0.0);
    for tilt in tilts {
        let (n, pos) = on(-3.0, BELOW, tilt);
        let want = light(&HORIZON, pos, n, matte, 0.0, None);
        let why = "linear sky: the ambient's horizon is not its own color";
        probe(pos, want, 3, why)?;
    }
    for aside in [0.0, 0.5, 0.75, 1.0] {
        let pos = Vec3::new(WALL + aside, BELOW, 0.0);
        let want = light(&CONE, pos, TOWARD, matte, 0.0, None);
        let why = "linear sky: the cone doesn't fade by the ramp squared";
        probe(pos, want, 3, why)?;
    }
    for (x, receives) in PANES {
        for (y, dark) in [(0.6, true), (-0.6, false)] {
            let pos = Vec3::new(x, BELOW + y, 0.0);
            let lit = |tint, visible| {
                lit::display(light(&SUNLIT, pos, TOWARD, (tint, 0, 0.0), visible, None))
            };
            let pane = lit(PANE, if dark && receives { 0.0 } else { 1.0 });
            let wall = lit(Color::WHITE, if dark { 0.0 } else { 1.0 });
            // Blended encoded, as ever.
            let a = PANE.a as f32 / 255.0;
            let mix = |p: u8, w: u8| (p as f32 * a + w as f32 * (1.0 - a) + 0.5) as u8;
            let want = Color::rgb(
                mix(pane.r, wall.r),
                mix(pane.g, wall.g),
                mix(pane.b, wall.b),
            );
            let why = match (dark, receives) {
                (true, true) => "linear sky: a pane told to receive the shadow doesn't",
                (true, false) => "linear sky: a pane receives a shadow it wasn't told to",
                _ => "linear sky: a pane in the sun is dark",
            };
            probe(pos, lit::linear(want), 3, why)?;
        }
    }
    Ok(true)
}
