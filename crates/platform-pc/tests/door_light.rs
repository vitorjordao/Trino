//! Light and shadow at a door (issue #377): a room with a doorway, its 5 cm
//! leaf lapping the frame, the sun outside and a lamp inside. Shut, neither
//! passes, not even along the seams; open, both do. Each picture is held
//! against the same one with that light off.
//!
//! The sun has one map, and a thin caster leaks at its foot by an amount that
//! grows with the map's texel, so with the shadow distance: with this door
//! nothing at 12 m, 37 pixels at 20 m, 369 at 40 m, 1023 at 60 m (the lamp's
//! own map never leaks). The test holds the door at 12 m; ADR 0133 has the
//! rule.
//!
//! Evidence: `target/evidence/door-light/`.

use std::path::PathBuf;

use trino_core::lit::{Ambient, LinearLight};
use trino_core::render3d::{Camera3, Light};
use trino_core::{
    Color, DEFAULT_LIGHT, DynVertex, DynamicMesh, LightShadow, LocalLight, Material, ModelId,
    ModelParams, Renderer, ShadowCast, ShadowSettings, Transform3, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const BOX: ModelId = ModelId(0x3771);

/// A white unit cube around the origin.
fn box_mesh() -> Vec<u8> {
    let (mut verts, mut idx) = (Vec::new(), Vec::new());
    for axis in 0..3 {
        for side in [-0.5f32, 0.5] {
            let at = |a: f32, b: f32| {
                let mut p = [0.0; 3];
                (p[axis], p[(axis + 1) % 3], p[(axis + 2) % 3]) = (side, a, b);
                Vec3::new(p[0], p[1], p[2])
            };
            let mut n = [0.0; 3];
            n[axis] = side.signum();
            let mut quad = [at(-0.5, -0.5), at(0.5, -0.5), at(0.5, 0.5), at(-0.5, 0.5)];
            if side < 0.0 {
                quad.reverse();
            }
            let first = verts.len() as u16;
            verts
                .extend(quad.map(|p| DynVertex::new(p, Vec3::new(n[0], n[1], n[2]), Color::WHITE)));
            idx.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
        }
    }
    let mesh = DynamicMesh::new(&verts, &idx);
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut blob).unwrap();
    blob
}

/// An axis-aligned box from `min` to `max`.
#[derive(Clone, Copy)]
struct Slab {
    min: Vec3,
    max: Vec3,
}

const fn slab(min: [f32; 3], max: [f32; 3]) -> Slab {
    Slab {
        min: Vec3::new(min[0], min[1], min[2]),
        max: Vec3::new(max[0], max[1], max[2]),
    }
}

/// The ground and floor, and a room 4 m wide, 4 m deep and 3 m high whose
/// front wall (0.2 m thick, z -0.2..0) has a doorway 1.24 x 2.3 m.
const HOUSE: [Slab; 8] = [
    slab([-9.0, -0.2, -9.0], [9.0, 0.0, 9.0]),
    slab([-2.2, 0.0, -0.2], [-0.62, 3.0, 0.0]),
    slab([0.62, 0.0, -0.2], [2.2, 3.0, 0.0]),
    slab([-0.62, 2.3, -0.2], [0.62, 3.0, 0.0]),
    slab([-2.2, 0.0, 4.0], [2.2, 3.0, 4.2]),
    slab([-2.2, 0.0, 0.0], [-2.0, 3.0, 4.0]),
    slab([2.0, 0.0, 0.0], [2.2, 3.0, 4.0]),
    slab([-2.2, 3.0, -0.2], [2.2, 3.2, 4.2]),
];

/// The leaf shut in the middle of the wall, lapping the frame by 2 cm.
const SHUT: Slab = slab([-0.64, 0.0, -0.125], [0.64, 2.32, -0.075]);
/// The leaf swung a quarter turn into the room.
const OPEN: Slab = slab([0.62, 0.0, -0.08], [0.67, 2.32, 1.2]);

const INSIDE: Camera3 = Camera3 {
    eye: Vec3::new(1.6, 2.6, 3.6),
    target: Vec3::new(-0.3, 0.2, 0.4),
    fov_y: 1.0,
    ..Camera3::DEFAULT
};
const OUTSIDE: Camera3 = Camera3 {
    eye: Vec3::new(2.4, 2.4, -4.0),
    target: Vec3::new(-0.1, 0.4, -0.4),
    fov_y: 1.0,
    ..Camera3::DEFAULT
};

const LAMP: LocalLight =
    LocalLight::point(Vec3::new(-0.3, 1.5, 1.8), Color::rgb(255, 214, 170), 8.0)
        .with_intensity(4.0);

/// A shadow distance at which one map holds this door.
const NEAR: f32 = 12.0;

/// The sun travels in through the doorway and down.
const SUN: Light = Light {
    dir: Vec3::new(0.1, -0.53, 0.84),
    ..DEFAULT_LIGHT
};

#[derive(Clone, Copy)]
struct Lights {
    sun: bool,
    lamp: bool,
}

fn frame(
    r: &mut PcRenderer,
    shadows: &ShadowSettings,
    camera: &Camera3,
    leaf: Slab,
    lights: Lights,
) -> Vec<u8> {
    let linear = LinearLight {
        sun: if lights.sun {
            Vec3::new(1.6, 1.5, 1.3)
        } else {
            Vec3::ZERO
        },
        ambient: Ambient::Flat(Vec3::new(0.05, 0.06, 0.08)),
        ..LinearLight::DEFAULT
    };
    r.begin_frame(Color::BLACK);
    r.set_camera(camera);
    r.set_light(&SUN);
    r.set_linear_light(Some(&linear));
    r.set_shadows(Some(shadows));
    if lights.lamp {
        r.set_local_lights(&[LAMP]);
        r.set_light_shadows(&[LightShadow::of(&LAMP)]);
    }
    for s in HOUSE.iter().chain([&leaf]) {
        let size = s.max - s.min;
        let m = Transform3 {
            position: s.min + size * 0.5,
            rotation: Vec3::ZERO,
            scale: size,
        }
        .matrix();
        let params = ModelParams {
            tint: Color::rgb(200, 195, 185),
            shadow: ShadowCast::Mesh,
            ..ModelParams::DEFAULT
        };
        r.draw_model_matrix(BOX, &m, Material::VertexLit, &params);
    }
    r.end_frame();
    r.read_offscreen()
}

/// How many pixels of `on` are brighter than `off` by more than `by`, the
/// largest difference and where it is.
fn lit_by(r: &PcRenderer, on: &[u8], off: &[u8], by: u8) -> (usize, u8, (u32, u32)) {
    let (w, _) = r.internal_size();
    let mut count = 0;
    let (mut worst, mut at) = (0, (0, 0));
    for (i, (a, b)) in on.chunks(4).zip(off.chunks(4)).enumerate() {
        let d = (0..3).map(|c| a[c].saturating_sub(b[c])).max().unwrap();
        count += usize::from(d > by);
        if d > worst {
            (worst, at) = (d, (i as u32 % w, i as u32 / w));
        }
    }
    (count, worst, at)
}

fn save(r: &PcRenderer, name: &str, img: &[u8]) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/evidence/door-light");
    std::fs::create_dir_all(&dir).unwrap();
    let (w, h) = r.internal_size();
    let file = std::fs::File::create(dir.join(format!("{name}.png"))).unwrap();
    let mut e = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(img).unwrap();
}

/// Hold the door shut and open, on both T&L paths, under `shadows`.
fn hold(shadows: &ShadowSettings, tag: &str) {
    let mut r = match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(r) => r,
        Err(e) => {
            if std::env::var("TRINO_REQUIRE_GPU").is_ok() {
                panic!("TRINO_REQUIRE_GPU set but no adapter: {e}");
            }
            eprintln!("skipping: no GPU adapter ({e})");
            return;
        }
    };
    r.upload_mesh(BOX, box_mesh());
    let off = Lights {
        sun: false,
        lamp: false,
    };
    let sun = Lights { sun: true, ..off };
    let lamp = Lights { lamp: true, ..off };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let path = if hw { "gpu" } else { "cpu" };
        // The sun seen from inside, the lamp seen from the street.
        for (name, camera, light) in [("sun", &INSIDE, sun), ("lamp", &OUTSIDE, lamp)] {
            for (state, leaf) in [("shut", SHUT), ("open", OPEN)] {
                let dark = frame(&mut r, shadows, camera, leaf, off);
                let on = frame(&mut r, shadows, camera, leaf, light);
                save(&r, &format!("{tag}_{name}_{state}_{path}"), &on);
                let (bright, worst, at) = lit_by(&r, &on, &dark, 3);
                let all = on.len() / 4;
                println!(
                    "{name} {state} {path}: {bright}/{all} pixels lit, worst {worst} at {at:?}"
                );
                if state == "shut" {
                    assert!(
                        worst <= 3,
                        "the {name} passes a shut door ({path}): {bright} pixels, up to \
                         {worst}/255 at {at:?}"
                    );
                } else {
                    assert!(
                        bright * 50 > all,
                        "the {name} does not pass an open door ({path}): {bright}/{all}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_shut_door_passes_no_sun_and_no_lamp_and_an_open_one_does() {
    let shadows = ShadowSettings {
        distance: NEAR,
        ..ShadowSettings::DEFAULT
    };
    hold(&shadows, "near");
}

/// The street's distance, where one map leaks (1023 pixels): cascades give
/// the near field a texel small enough (ADR 0133).
#[test]
#[ignore = "needs ShadowSettings::cascades (#379): add `cascades: 3` below and drop this"]
fn a_shut_door_holds_at_the_streets_distance_with_cascades() {
    let shadows = ShadowSettings {
        distance: 60.0,
        // cascades: 3,
        ..ShadowSettings::DEFAULT
    };
    hold(&shadows, "cascades");
}
