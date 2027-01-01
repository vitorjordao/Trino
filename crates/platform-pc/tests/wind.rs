//! Wind sway on the PC renderer (issue #374, ADR 0130): the GPU T&L's sway
//! is the CPU reference's (single and instanced draws, lit and unlit),
//! without wind or sway the frame is byte for byte the plain one with the
//! same pipelines, and shadows bend with their casters. Evidence PNGs in
//! `target/evidence/wind`. GPU-gated like the goldens.

use std::path::PathBuf;

use trino_core::render3d::{Camera3, Light};
use trino_core::wind::Wind;
use trino_core::{
    Color, DynVertex, DynamicMesh, Instance, Mat34, Material, ModelId, ModelParams, Renderer,
    Screen, Shading, ShadowCast, ShadowSettings, Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile, tnl_oracle};

const FLOOR: ModelId = ModelId(71);
const BLADE: ModelId = ModelId(72);
const W: u32 = 320;
const H: u32 = 240;
const WIND: Wind = Wind {
    direction: Vec2 { x: 1.0, y: 0.3 },
    strength: 0.5,
    gust: 0.5,
    gust_size: 3.0,
    gust_speed: 1.5,
    flutter: 0.03,
};

/// One GPU test at a time (parallel headless devices crash some drivers).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn headless() -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(mut r) => {
            r.set_internal_size(W, H);
            r.set_hw_tnl(true);
            r.upload_mesh(FLOOR, floor());
            r.upload_mesh(BLADE, blade());
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

fn save(name: &str, w: u32, h: u32, rgba: &[u8]) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/evidence/wind")
        .join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut e = png::Encoder::new(std::fs::File::create(path).unwrap(), w, h);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(rgba).unwrap();
}

fn blob(v: &[DynVertex], i: &[u16]) -> Vec<u8> {
    let mesh = DynamicMesh::new(v, i);
    let mut b = vec![0; mesh.tmdl_len().unwrap()];
    assert_eq!(mesh.write_tmdl(&mut b), Ok(b.len()));
    b
}

/// A 12 m floor in 24 x 24 quads.
fn floor() -> Vec<u8> {
    let n = Vec3::new(0.0, 1.0, 0.0);
    let c = Color::rgb(150, 130, 100);
    let (mut v, mut i) = (Vec::new(), Vec::new());
    for z in 0..=24u16 {
        for x in 0..=24u16 {
            let p = Vec3::new(x as f32 * 0.5 - 6.0, 0.0, z as f32 * 0.5 - 6.0);
            v.push(DynVertex::new(p, n, c));
        }
    }
    for z in 0..24u16 {
        for x in 0..24u16 {
            let a = z * 25 + x;
            i.extend_from_slice(&[a, a + 25, a + 1, a + 1, a + 25, a + 26]);
        }
    }
    blob(&v, &i)
}

/// A 1 m blade of six segments, its root at the origin.
fn blade() -> Vec<u8> {
    let n = Vec3::new(0.0, 0.3, -1.0).normalized();
    let (mut v, mut i) = (Vec::new(), Vec::new());
    for k in 0..=6u16 {
        let t = k as f32 / 6.0;
        let half = 0.09 * (1.0 - t * 0.8);
        let c = Color::rgb(40 + (t * 90.0) as u8, 110 + (t * 100.0) as u8, 40);
        v.push(DynVertex::new(Vec3::new(-half, t, 0.0), n, c));
        v.push(DynVertex::new(Vec3::new(half, t, 0.0), n, c));
    }
    for k in 0..6u16 {
        let a = k * 2;
        i.extend_from_slice(&[a, a + 2, a + 1, a + 1, a + 2, a + 3]);
    }
    blob(&v, &i)
}

fn places() -> Vec<Mat34> {
    let mut out = Vec::new();
    for z in 0..5 {
        for x in 0..9 {
            let k = (x * 7 + z * 13) % 10;
            let at = Vec3::new(
                x as f32 * 0.45 - 1.8 + k as f32 * 0.02,
                0.0,
                z as f32 * 0.5 - 0.6,
            );
            let s = 0.6 + k as f32 * 0.05;
            out.push(Mat34::from_rotation_scale_translation(
                Vec3::new(0.0, k as f32 * 0.6, 0.0),
                Vec3::new(s, s, s),
                at,
            ));
        }
    }
    out
}

#[derive(Clone, Copy)]
struct Shot {
    wind: Option<Wind>,
    sway: f32,
    shading: Shading,
    instanced: bool,
    shadows: bool,
    cast: ShadowCast,
}

const STILL: Shot = Shot {
    wind: None,
    sway: 0.0,
    shading: Shading::Gouraud,
    instanced: false,
    shadows: false,
    cast: ShadowCast::None,
};

const BLOWN: Shot = Shot {
    wind: Some(WIND),
    sway: 1.0,
    ..STILL
};

fn draw(r: &mut PcRenderer, shot: Shot) -> Vec<u8> {
    r.begin_frame(Color::rgb(30, 40, 60));
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 2.2, -3.6),
        target: Vec3::new(0.0, 0.4, 0.4),
        fov_y: 55f32.to_radians(),
        ..Camera3::DEFAULT
    });
    r.set_light(&Light {
        dir: Vec3::new(0.8, -0.6, 0.2).normalized(),
        ..Light::DEFAULT
    });
    if shot.shadows {
        r.set_shadows(Some(&ShadowSettings {
            distance: 12.0,
            map_size: 1024,
            ..ShadowSettings::DEFAULT
        }));
    }
    r.set_wind(1.5, shot.wind.as_ref());
    r.draw_model_matrix(
        FLOOR,
        &Mat34::IDENTITY,
        Material::VertexLit,
        &ModelParams::DEFAULT,
    );
    r.set_sway(shot.sway);
    let params = ModelParams {
        shading: shot.shading,
        double_sided: true,
        shadow: shot.cast,
        ..ModelParams::DEFAULT
    };
    if shot.instanced {
        let copies: Vec<Instance> = places().iter().map(|m| Instance::new(*m)).collect();
        r.draw_model_instances(BLADE, &copies, &params);
    } else {
        for m in places() {
            r.draw_model_matrix(BLADE, &m, Material::VertexLit, &params);
        }
    }
    r.end_frame();
    r.read_offscreen()
}

/// Share of pixels that differ by more than 8 of 255.
fn changed(a: &[u8], b: &[u8]) -> f32 {
    let far = a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .filter(|(a, b)| (0..3).any(|k| a[k].abs_diff(b[k]) > 8))
        .count();
    far as f32 / (a.len() / 4) as f32
}

#[test]
fn the_gpu_sways_as_the_cpu_reference_does() {
    let _g = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let still = draw(&mut r, STILL);
    let size = r.screen_size(Screen::Top).unwrap();
    let (w, h) = (size.x as u32, size.y as u32);
    save("still.png", w, h, &still);
    for (name, shading, instanced) in [
        ("lit", Shading::Gouraud, false),
        ("lit_instanced", Shading::Gouraud, true),
        ("unlit_instanced", Shading::Unlit, true),
    ] {
        let shot = Shot {
            shading,
            instanced,
            ..BLOWN
        };
        let diff = tnl_oracle::compare(&mut r, |r| draw(r, shot)).expect("the GPU path");
        assert!(diff.gpu_draws > 40, "{name}: {}", diff.gpu_draws);
        let (dw, dh, side) = diff.side_by_side();
        save(&format!("{name}_gpu_cpu.png"), dw, dh, &side);
        diff.assert_within(name);
        if shading == Shading::Gouraud {
            let share = changed(&diff.gpu, &still);
            assert!(share > 0.02, "{name}: the wind moved only {share}");
        }
    }
}

#[test]
fn without_wind_or_sway_the_frame_and_the_pipelines_are_the_plain_ones() {
    let _g = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    for instanced in [false, true] {
        let plain = Shot { instanced, ..STILL };
        let want = draw(&mut r, plain);
        // A second frame: `last_frame` counts what the first one built.
        assert_eq!(draw(&mut r, plain), want);
        let pipes = format!("{:?}", r.pipeline_counts());
        // The wind of one frame ends with it.
        assert_ne!(draw(&mut r, Shot { instanced, ..BLOWN }), want);
        assert_eq!(draw(&mut r, plain), want, "nothing carries over");
        for shot in [
            Shot { sway: 1.0, ..plain },
            Shot {
                wind: Some(WIND),
                ..plain
            },
            Shot {
                wind: Some(Wind::CALM),
                sway: 1.0,
                ..plain
            },
            // Flat faces stand: their normals are the rest pose's.
            Shot {
                shading: Shading::Flat,
                ..BLOWN
            },
        ] {
            let flat = Shot {
                shading: shot.shading,
                ..plain
            };
            let want = draw(&mut r, flat);
            assert_eq!(draw(&mut r, Shot { instanced, ..shot }), want);
        }
        assert_eq!(format!("{:?}", r.pipeline_counts()), pipes);
    }
}

#[test]
fn shadows_bend_with_their_casters() {
    let _g = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let shadowed = |wind: Option<Wind>, cast| Shot {
        wind,
        sway: 1.0,
        shadows: true,
        instanced: true,
        cast,
        ..STILL
    };
    // The shadow's pixels: with casting and without, the rest the same.
    let mut masks = Vec::new();
    for wind in [None, Some(WIND)] {
        let with = draw(&mut r, shadowed(wind, ShadowCast::Mesh));
        assert_eq!(r.frame_times().shadow_maps, 1);
        let without = draw(&mut r, shadowed(wind, ShadowCast::None));
        let mask: Vec<bool> = with
            .as_chunks::<4>()
            .0
            .iter()
            .zip(without.as_chunks::<4>().0)
            .map(|(a, b)| (0..3).any(|k| a[k].abs_diff(b[k]) > 8))
            .collect();
        assert!(mask.iter().filter(|m| **m).count() > 500, "shadows show");
        masks.push(mask);
    }
    let moved = masks[0]
        .iter()
        .zip(&masks[1])
        .filter(|(a, b)| a != b)
        .count();
    assert!(moved > 400, "the shadows moved: {moved}");
    let shot = shadowed(Some(WIND), ShadowCast::Mesh);
    let diff = tnl_oracle::compare(&mut r, |r| draw(r, shot)).expect("the GPU path");
    let (dw, dh, side) = diff.side_by_side();
    save("shadows_gpu_cpu.png", dw, dh, &side);
    diff.assert_within("shadows");
}
