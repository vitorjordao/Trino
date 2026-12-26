//! The normal bias of the sun's shadow map (issue #308, ADR 0025 §13): a
//! caster is pulled in along its own normals where the light grazes it, so a
//! post casts a shadow narrower than itself, by a law worked out here from
//! the geometry alone. Upright cylinders under a light at 45°, their
//! shadow's width the integral of the darkening across it over its full
//! depth. GPU-gated like the goldens.

use trino_asset_pipeline::rig::{Binding, chain};
use trino_core::lit::{Ambient, LinearLight};
use trino_core::render3d::{Camera3, Light};
use trino_core::{
    Color, DynVertex, DynamicMesh, Mat34, Material, ModelId, ModelParams, Renderer, ShadowCast,
    ShadowSettings, Transform3, Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());

const FLOOR: ModelId = ModelId(0x3081);
const POST: ModelId = ModelId(0x3082);

const W: u32 = 960;
const H: u32 = 240;

/// The light at 45° toward +z: a caster's shadow lies past it along z, its
/// width along x.
const S: f32 = std::f32::consts::FRAC_1_SQRT_2;
const SUN: Light = Light {
    dir: Vec3::new(0.0, -S, S),
    ambient: 0.4,
    color: Color::WHITE,
    ambient_color: Color::WHITE,
    ..Light::DEFAULT
};

/// Straight down on the shadow, 4 m wide across the picture.
const CAMERA: Camera3 = Camera3 {
    eye: Vec3::new(0.0, 8.0, 2.0),
    target: Vec3::new(0.0, 0.0, 2.0),
    fov_y: 0.125,
    up: Vec3::new(0.0, 0.0, 1.0),
    ..Camera3::DEFAULT
};

/// The linear tier's two lights.
const SUN_LINEAR: f32 = 0.6;
const SKY_LINEAR: f32 = 0.1;

const SIZE: u16 = 512;
const DISTANCE: f32 = 12.0;

/// The world size of a texel of the map these settings give.
fn texel() -> f32 {
    let aspect = W as f32 / H as f32;
    trino_core::shadow::map_fit(&CAMERA, aspect, SUN.dir, DISTANCE, SIZE, &[])
        .unwrap()
        .texel
}

fn settings(bias: f32, softness: u8) -> ShadowSettings {
    ShadowSettings {
        map_size: SIZE,
        distance: DISTANCE,
        softness,
        normal_bias: bias,
        color: Color::rgba(0, 0, 0, 200),
        ..ShadowSettings::DEFAULT
    }
}

/// How the caster reaches the renderer.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Baked,
    Dynamic,
    Instanced,
}

/// An upright tube of radius `r` closed by its smooth normals, 4 m tall.
fn tube(r: f32) -> (Vec<DynVertex>, Vec<u16>) {
    const N: u16 = 128;
    let mut v = Vec::new();
    for i in 0..N {
        let (s, c) = (std::f32::consts::TAU * f32::from(i) / f32::from(N)).sin_cos();
        for y in [0.0, 4.0] {
            let n = Vec3::new(c, 0.0, s);
            v.push(DynVertex::new(
                Vec3::new(r * c, y, r * s),
                n,
                Color::rgb(200, 200, 200),
            ));
        }
    }
    let mut idx = Vec::new();
    for i in 0..N {
        let (a, b) = (2 * i, 2 * ((i + 1) % N));
        idx.extend([a, a + 1, b, b, a + 1, b + 1]);
    }
    (v, idx)
}

/// A box `size` standing on the floor, a normal per face.
fn block(size: Vec3) -> (Vec<DynVertex>, Vec<u16>) {
    let (mut v, mut idx) = (Vec::new(), Vec::new());
    for axis in 0..3 {
        for side in [-0.5f32, 0.5] {
            let at = |a: f32, b: f32| {
                let mut p = [0.0; 3];
                (p[axis], p[(axis + 1) % 3], p[(axis + 2) % 3]) = (side, a, b);
                Vec3::new(p[0] * size.x, (p[1] + 0.5) * size.y, p[2] * size.z)
            };
            let mut n = [0.0; 3];
            n[axis] = side.signum();
            let mut quad = [at(-0.5, -0.5), at(0.5, -0.5), at(0.5, 0.5), at(-0.5, 0.5)];
            if side < 0.0 {
                quad.reverse();
            }
            let first = v.len() as u16;
            let n = Vec3::new(n[0], n[1], n[2]);
            v.extend(quad.map(|p| DynVertex::new(p, n, Color::rgb(200, 200, 200))));
            idx.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
        }
    }
    (v, idx)
}

fn bake(v: &[DynVertex], i: &[u16]) -> Vec<u8> {
    let mesh = DynamicMesh::new(v, i);
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut blob).unwrap();
    blob
}

fn headless() -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(mut r) => {
            r.set_internal_size(W, H);
            let up = Vec3::new(0.0, 1.0, 0.0);
            let quad = [(-9.0, -9.0), (-9.0, 9.0), (9.0, 9.0), (9.0, -9.0)]
                .map(|(x, z)| DynVertex::new(Vec3::new(x, 0.0, z), up, Color::WHITE));
            r.upload_mesh(FLOOR, bake(&quad, &[0, 1, 2, 0, 2, 3]));
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

struct Shot<'a> {
    mesh: &'a (Vec<DynVertex>, Vec<u16>),
    way: Way,
    /// The linear tier reads the map in its own shader.
    linear: bool,
    double_sided: bool,
    settings: ShadowSettings,
}

/// The frame's middle row of pixels, the shadow across its width: with the
/// caster `at` that far along x, or without it.
fn row(r: &mut PcRenderer, s: &Shot<'_>, at: Option<f32>) -> Vec<f32> {
    r.begin_frame(Color::BLACK);
    r.set_camera(&CAMERA);
    r.set_light(&SUN);
    if s.linear {
        r.set_linear_light(Some(&LinearLight {
            sun: Vec3::ONE * SUN_LINEAR,
            ambient: Ambient::Flat(Vec3::ONE * SKY_LINEAR),
            ..LinearLight::DEFAULT
        }));
    }
    r.set_shadows(Some(&s.settings));
    let floor = ModelParams::DEFAULT;
    r.draw_model_matrix(FLOOR, &Mat34::IDENTITY, Material::VertexLit, &floor);
    if let Some(x) = at {
        let p = ModelParams {
            shadow: ShadowCast::Mesh,
            double_sided: s.double_sided,
            ..ModelParams::DEFAULT
        };
        let m = moved(x);
        match s.way {
            Way::Baked => r.draw_model_matrix(POST, &m, Material::VertexLit, &p),
            Way::Dynamic => r.draw_mesh(&DynamicMesh::new(&s.mesh.0, &s.mesh.1), &m, &p),
            Way::Instanced => {
                r.draw_model_instances(POST, &[trino_core::Instance::new(m)], &p);
            }
        }
    }
    r.end_frame();
    middle(&r.read_offscreen(), s.linear)
}

/// The green of the picture's middle row, in linear light if asked.
fn middle(img: &[u8], linear: bool) -> Vec<f32> {
    let start = (H / 2 * W * 4) as usize;
    img[start..start + W as usize * 4]
        .chunks(4)
        .map(|p| match linear {
            true => trino_core::lit::linear(Color::rgb(p[1], 0, 0)).x,
            false => f32::from(p[1]) / 255.0,
        })
        .collect()
}

fn moved(x: f32) -> Mat34 {
    Transform3 {
        position: Vec3::new(x, 0.0, 0.0),
        ..Transform3::default()
    }
    .matrix()
}

/// The shadow's width in texels.
fn width(r: &mut PcRenderer, s: &Shot<'_>) -> f32 {
    r.upload_mesh(POST, bake(&s.mesh.0, &s.mesh.1));
    width_of(s.linear, |at| row(r, s, at))
}

/// The integral of the darkening over the depth of a whole shadow, in
/// texels. The map holds whole texels, so an edge falls on one or the next:
/// the mean over casters stepped along a texel is where it is.
fn width_of(linear: bool, mut row: impl FnMut(Option<f32>) -> Vec<f32>) -> f32 {
    const STEPS: usize = 16;
    let bare = row(None);
    let dark: f32 = (0..STEPS)
        .map(|k| {
            let on = row(Some((k as f32 + 0.5) / STEPS as f32 * texel()));
            bare.iter().zip(&on).map(|(a, b)| a - b).sum::<f32>()
        })
        .sum();
    // What a whole shadow takes of the floor, worked out by hand: the color
    // of `settings` in the base tier, all of the sun's light in the other.
    let share = match linear {
        true => SUN_LINEAR * S / (SUN_LINEAR * S + SKY_LINEAR),
        false => 200.0 / 255.0,
    };
    let full = bare[W as usize / 2] * share;
    // A pixel of the floor, by the engine's own projection.
    let size = Vec2::new(W as f32, H as f32);
    let at = |x: f32| CAMERA.world_to_screen(Vec3::new(x, 0.0, 2.0), size);
    let per_pixel = 1.0 / (at(1.0).unwrap().x - at(0.0).unwrap().x).abs();
    dark / STEPS as f32 / full * per_pixel / texel()
}

/// The width a cylinder of radius `r` casts pulled by `s0` (texels both).
fn law(r: f32, s0: f32) -> f32 {
    (0..=9000)
        .map(|k| (k as f32 / 100.0).to_radians())
        .map(|t| 2.0 * (r - s0 * (1.0 - S * t.cos())) * t.sin())
        .fold(0.0, f32::max)
}

#[test]
fn a_cylinder_casts_the_width_the_law_says() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless() else { return };
    let mut worst = 0f32;
    for radius in [2.0, 4.0, 8.0, 16.0] {
        let mesh = tube(radius * texel());
        for bias in [0.0, 1.25, 2.5] {
            if radius < 4.0 && bias > 2.0 {
                continue; // Past its radius it turns inside out.
            }
            // The linear tier and the soft edge read the same map: one radius.
            for (linear, softness) in [(false, 0), (true, 0), (false, 160)] {
                if radius != 4.0 && (linear || softness > 0) {
                    continue;
                }
                let s = Shot {
                    mesh: &mesh,
                    way: Way::Baked,
                    linear,
                    double_sided: false,
                    settings: settings(bias, softness),
                };
                let (got, want) = (width(&mut r, &s), law(radius, bias));
                println!(
                    "radius {radius}, bias {bias}, linear {linear}, softness {softness}: {got:.3}, law {want:.3}"
                );
                worst = worst.max((got - want).abs());
            }
        }
    }
    println!("worst: {worst:.3} texel");
    assert!(worst <= 0.1, "{worst} texel off the law");
}

/// Written each frame, one of many copies, or drawn from both sides: the
/// same shadow.
#[test]
fn every_caster_is_pulled_alike() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless() else { return };
    let mesh = tube(4.0 * texel());
    for bias in [0.0, 2.5] {
        for (way, double_sided) in [
            (Way::Dynamic, false),
            (Way::Instanced, false),
            (Way::Baked, true),
            (Way::Dynamic, true),
        ] {
            let s = Shot {
                mesh: &mesh,
                way,
                linear: false,
                double_sided,
                settings: settings(bias, 0),
            };
            let (got, want) = (width(&mut r, &s), law(4.0, bias));
            assert!(
                (got - want).abs() <= 0.1,
                "{way:?}, bias {bias}: {got} for {want}"
            );
        }
    }
}

/// A board square to the light keeps its width (its lit face moves by
/// nothing); the same board without normals keeps it at any angle.
#[test]
fn a_plate_that_faces_the_light_keeps_its_width() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless() else { return };
    let t = texel();
    let tilted = |size: Vec3| {
        // Its face turned up to the light, 45° about x, its shadow under the
        // camera and itself out of the way.
        let (mut v, i) = block(size);
        let m = Transform3 {
            position: Vec3::new(0.0, 1.5 - 0.75 * S, 0.5 - 0.75 * S),
            rotation: Vec3::new(std::f32::consts::FRAC_PI_4, 0.0, 0.0),
            ..Transform3::default()
        }
        .matrix();
        for v in &mut v {
            v.position = m.transform_point(v.position);
            v.normal = m.transform_dir(v.normal);
        }
        (v, i)
    };
    let plate = tilted(Vec3::new(6.0 * t, 1.5, 0.5 * t));
    let mut bare = tube(4.0 * t);
    for v in &mut bare.0 {
        v.normal = Vec3::ZERO;
    }
    for (name, mesh, want) in [("plate", &plate, 6.0), ("no normals", &bare, 8.0)] {
        for bias in [0.0, 1.25, 2.5] {
            let s = Shot {
                mesh,
                way: Way::Dynamic,
                linear: false,
                double_sided: false,
                settings: settings(bias, 0),
            };
            let got = width(&mut r, &s);
            println!("{name}, bias {bias}: {got:.3}");
            assert!((got - want).abs() <= 0.1, "{name}, bias {bias}: {got}");
        }
    }
}

/// The pose turns a skin's normals before the pull: a tube bound lying down
/// and stood up by its joints casts what one built upright does, from a
/// limb's rigid joints and from blended ones.
#[test]
fn a_posed_skin_is_pulled_along_its_posed_normals() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless() else { return };
    let turn = |degrees: f32| {
        Transform3 {
            rotation: Vec3::new(degrees.to_radians(), 0.0, 0.0),
            ..Transform3::default()
        }
        .matrix()
    };
    let (lie, stand) = (turn(90.0), turn(-90.0));
    for binding in [Binding::Rigid, Binding::Two] {
        let mut data = chain(2, 2, 128, 4.0, binding, 2);
        let slim = 4.0 * texel() / 0.25;
        for (p, n) in data.positions.iter_mut().zip(&mut data.normals) {
            let at = lie.transform_point(Vec3::new(p[0] * slim, p[1], p[2] * slim));
            let to = lie.transform_dir(Vec3::new(n[0], n[1], n[2]));
            (*p, *n) = ([at.x, at.y, at.z], [to.x, to.y, to.z]);
        }
        r.upload_mesh(POST, data.encode().unwrap());
        // The joints bind at 0 and 4 m up: each stands the whole tube up.
        let pose = [0.0, 4.0].map(|y| {
            stand.mul(
                &Transform3 {
                    position: Vec3::new(0.0, y, 0.0),
                    ..Transform3::default()
                }
                .matrix(),
            )
        });
        for bias in [0.0, 2.5] {
            let shot = |at: Option<f32>| {
                r.begin_frame(Color::BLACK);
                r.set_camera(&CAMERA);
                r.set_light(&SUN);
                r.set_shadows(Some(&settings(bias, 0)));
                let floor = ModelParams::DEFAULT;
                r.draw_model_matrix(FLOOR, &Mat34::IDENTITY, Material::VertexLit, &floor);
                if let Some(x) = at {
                    let anim = r.push_joint_pose(POST, &pose, None);
                    assert!(anim.is_some());
                    let p = ModelParams {
                        shadow: ShadowCast::Mesh,
                        anim,
                        ..ModelParams::DEFAULT
                    };
                    r.draw_model_matrix(POST, &moved(x), Material::VertexLit, &p);
                }
                r.end_frame();
                middle(&r.read_offscreen(), false)
            };
            let (got, want) = (width_of(false, shot), law(4.0, bias));
            println!("{binding:?}, bias {bias}: {got:.3}, law {want:.3}");
            assert!((got - want).abs() <= 0.1, "{binding:?}, bias {bias}: {got}");
        }
    }
}

/// The bias asked for after the caster was drawn (a frame's last
/// `set_shadows` counts): the mesh kept no normals and casts whole.
#[test]
fn a_bias_asked_for_late_leaves_the_mesh_whole() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless() else { return };
    let (v, i) = tube(4.0 * texel());
    let shot = |at: Option<f32>| {
        r.begin_frame(Color::BLACK);
        r.set_camera(&CAMERA);
        r.set_light(&SUN);
        r.set_shadows(Some(&settings(0.0, 0)));
        r.draw_model_matrix(
            FLOOR,
            &Mat34::IDENTITY,
            Material::VertexLit,
            &ModelParams::DEFAULT,
        );
        if let Some(x) = at {
            let p = ModelParams {
                shadow: ShadowCast::Mesh,
                ..ModelParams::DEFAULT
            };
            r.draw_mesh(&DynamicMesh::new(&v, &i), &moved(x), &p);
        }
        r.set_shadows(Some(&settings(2.5, 0)));
        r.end_frame();
        middle(&r.read_offscreen(), false)
    };
    let got = width_of(false, shot);
    assert!((got - 8.0).abs() <= 0.1, "{got}");
}

/// What casts too must not shadow itself: with the receiver's own offset off,
/// a floor under a sun up to 75° off its normal, square to the map or across
/// it, under every filter. Without a bias a hard edge is as clean up to 45°;
/// the last steps of softness are not, as they weren't before there was one:
/// printed, not asserted.
#[test]
fn a_lit_face_does_not_shadow_itself() {
    use trino_core::quality::{QualitySettings, ShadowSetting};
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless() else { return };
    let (mut wrong, mut held) = (Vec::new(), 0);
    for quality in [
        ShadowSetting::Low,
        ShadowSetting::Medium,
        ShadowSetting::High,
    ] {
        r.apply_quality(&QualitySettings {
            shadows: quality,
            ..QualitySettings::HIGH
        });
        for (linear, growth) in [(false, 0.0), (true, 0.0), (false, 0.5)] {
            for softness in [0, 160, 255] {
                for bias in [0.0, 1.25] {
                    for tilt in [0.0f32, 45.0, 60.0, 75.0] {
                        for turn in [0.0f32, 27.0, 45.0] {
                            let (s, c) = tilt.to_radians().sin_cos();
                            let (ts, tc) = turn.to_radians().sin_cos();
                            let sun = Light {
                                dir: Vec3::new(s * ts, -c, s * tc),
                                ..SUN
                            };
                            let set = ShadowSettings {
                                soft_growth: growth,
                                ..settings(bias, softness)
                            };
                            let mut shot = |cast| {
                                r.begin_frame(Color::BLACK);
                                r.set_camera(&CAMERA);
                                r.set_light(&sun);
                                r.set_linear_light(linear.then_some(&LinearLight::DEFAULT));
                                r.set_shadows(Some(&set));
                                let p = ModelParams {
                                    shadow: cast,
                                    ..ModelParams::DEFAULT
                                };
                                let floor = Mat34::IDENTITY;
                                r.draw_model_matrix(FLOOR, &floor, Material::VertexLit, &p);
                                r.end_frame();
                                r.read_offscreen()
                            };
                            let clean = shot(ShadowCast::None);
                            let got = shot(ShadowCast::Mesh);
                            let off = clean.iter().zip(&got).map(|(a, b)| a.abs_diff(*b)).max();
                            if off > Some(1) {
                                let plain = softness == 0 && growth == 0.0 && tilt <= 45.0;
                                held += usize::from(bias > 0.0 || plain);
                                wrong.push(format!(
                                    "{quality:?}, linear {linear}, growth {growth}, softness \
                                     {softness}, bias {bias}, {tilt} deg turned {turn}: {off:?}"
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    println!(
        "{} wrong, {held} of them held:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert_eq!(held, 0);
}

/// How far past a thin wall its shadow starts, in texels: the depth the slope
/// is let gain under a soft filter doesn't part them by more than this.
#[test]
fn a_biased_shadow_starts_near_the_foot() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless() else { return };
    let radius = 2.0 * texel();
    let mesh = block(Vec3::new(2.0, 4.0, 2.0 * radius));
    r.upload_mesh(POST, bake(&mesh.0, &mesh.1));
    // The picture's rows run along z, past the wall's top.
    let camera = Camera3 {
        eye: Vec3::new(0.0, 8.0, 1.0),
        target: Vec3::new(0.0, 0.0, 1.0),
        up: Vec3::new(1.0, 0.0, 0.0),
        ..CAMERA
    };
    let size = Vec2::new(W as f32, H as f32);
    let px = |z: f32| {
        camera
            .world_to_screen(Vec3::new(0.0, 0.0, z), size)
            .unwrap()
            .x
    };
    let foot = px(radius);
    let step = (px(radius + texel()) - foot).signum();
    for (bias, softness) in [(0.0, 0), (0.0, 160), (1.25, 0), (1.25, 160)] {
        let mut shot = |shadow| {
            r.begin_frame(Color::BLACK);
            r.set_camera(&camera);
            r.set_light(&SUN);
            r.set_shadows(Some(&settings(bias, softness)));
            let floor = ModelParams::DEFAULT;
            r.draw_model_matrix(FLOOR, &Mat34::IDENTITY, Material::VertexLit, &floor);
            let p = ModelParams { shadow, ..floor };
            r.draw_model_matrix(POST, &Mat34::IDENTITY, Material::VertexLit, &p);
            r.end_frame();
            middle(&r.read_offscreen(), false)
        };
        let (bare, on) = (shot(ShadowCast::None), shot(ShadowCast::Mesh));
        let half = |k: i32| {
            let at = (foot + step * (k as f32 + 0.5)) as usize;
            on[at] < bare[at] * (1.0 - 100.0 / 255.0)
        };
        let start = (0..200).find(|k| half(*k)).expect("a shadow");
        let gap = start as f32 / (px(radius + texel()) - foot).abs();
        println!("bias {bias}, softness {softness}: {gap:.2} texel");
        assert!(gap <= 0.5, "bias {bias}, softness {softness}: {gap}");
    }
}
