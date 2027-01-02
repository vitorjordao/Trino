//! Wind sway on the PC renderer (issue #374, ADR 0130): the GPU T&L's sway
//! is the CPU reference's (single and instanced draws, lit and unlit),
//! without wind or sway the frame is byte for byte the plain one with the
//! same pipelines, and shadows bend with their casters. Evidence PNGs in
//! `target/evidence/wind`. GPU-gated like the goldens.

use std::path::PathBuf;

use trino_core::math3d::Quat;
use trino_core::render3d::Mesh;
use trino_core::render3d::{Camera3, Light};
use trino_core::wind::Wind;
use trino_core::{
    Color, DetailTexture, DynVertex, DynamicMesh, Instance, LodFade, Mat34, Material, ModelId,
    ModelParams, Renderer, Screen, Shading, ShadowCast, ShadowSettings, SpriteId, Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile, tnl_oracle};

const FLOOR: ModelId = ModelId(71);
const BLADE: ModelId = ModelId(72);
/// The blade's shape with UVs over it.
const CARD: ModelId = ModelId(73);
/// A mask: stripes of holes.
const MASK: SpriteId = SpriteId(74);
/// Opaque stripes, and a detail layer over them.
const STRIPES: SpriteId = SpriteId(75);
const GRAIN: SpriteId = SpriteId(76);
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
            r.upload_mesh(CARD, card());
            let texels = |f: fn(u32) -> [u8; 4]| (0..64).flat_map(f).collect::<Vec<u8>>();
            r.upload_sprite(
                MASK,
                8,
                8,
                &texels(|k| [255, 255, 255, if k % 8 % 4 < 2 { 255 } else { 0 }]),
            );
            r.upload_sprite(
                STRIPES,
                8,
                8,
                &texels(|k| [if k % 4 < 2 { 250 } else { 160 }, 220, 200, 255]),
            );
            r.upload_sprite(
                GRAIN,
                8,
                8,
                &texels(|k| {
                    let g = if (k % 8 + k / 8) % 2 == 0 { 255 } else { 90 };
                    [g, g, g, 255]
                }),
            );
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
    upright(false)
}

fn card() -> Vec<u8> {
    upright(true)
}

fn upright(uvs: bool) -> Vec<u8> {
    let n = Vec3::new(0.0, 0.3, -1.0).normalized();
    let (mut v, mut i) = (Vec::new(), Vec::new());
    for k in 0..=6u16 {
        let t = k as f32 / 6.0;
        let half = 0.09 * (1.0 - t * 0.8);
        let c = Color::rgb(40 + (t * 90.0) as u8, 110 + (t * 100.0) as u8, 40);
        for (x, u) in [(-half, 0.0), (half, 1.0)] {
            let mut p = DynVertex::new(Vec3::new(x, t, 0.0), n, c);
            p.uv = Vec2 { x: u, y: t };
            v.push(p);
        }
    }
    for k in 0..6u16 {
        let a = k * 2;
        i.extend_from_slice(&[a, a + 2, a + 1, a + 1, a + 2, a + 3]);
    }
    let mut mesh = DynamicMesh::new(&v, &i);
    mesh.uvs = uvs;
    let mut b = vec![0; mesh.tmdl_len().unwrap()];
    assert_eq!(mesh.write_tmdl(&mut b), Ok(b.len()));
    b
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
    /// Maps of the sun.
    cascades: u8,
    cast: ShadowCast,
    blade: ModelId,
    linear: bool,
}

const STILL: Shot = Shot {
    wind: None,
    sway: 0.0,
    shading: Shading::Gouraud,
    instanced: false,
    shadows: false,
    cascades: 1,
    cast: ShadowCast::None,
    blade: BLADE,
    linear: false,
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
    let light = Light {
        dir: Vec3::new(0.8, -0.6, 0.2).normalized(),
        ..Light::DEFAULT
    };
    r.set_light(&light);
    if shot.linear {
        r.set_linear_light(Some(&trino_core::lit::LinearLight::from_light(&light)));
    }
    if shot.shadows {
        r.set_shadows(Some(&ShadowSettings {
            distance: 12.0,
            map_size: 1024,
            cascades: shot.cascades,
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
        r.draw_model_instances(shot.blade, &copies, &params);
    } else {
        for m in places() {
            r.draw_model_matrix(shot.blade, &m, Material::VertexLit, &params);
        }
    }
    r.end_frame();
    r.read_offscreen()
}

/// The cards of [`places`] in the wind, each with its own sway and its own
/// share of a change of level.
#[allow(clippy::too_many_arguments)]
fn cards(
    r: &mut PcRenderer,
    wind: Option<Wind>,
    params: ModelParams,
    cutoff: Option<f32>,
    sway: fn(usize) -> f32,
    fade: fn(usize) -> Option<LodFade>,
) -> Vec<u8> {
    r.begin_frame(Color::rgb(30, 40, 60));
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 2.2, -3.6),
        target: Vec3::new(0.0, 0.4, 0.4),
        fov_y: 55f32.to_radians(),
        ..Camera3::DEFAULT
    });
    r.set_light(&Light::DEFAULT);
    r.set_wind(1.5, wind.as_ref());
    let params = ModelParams {
        double_sided: true,
        ..params
    };
    for (k, m) in places().into_iter().enumerate() {
        r.set_sway(sway(k));
        assert!(r.set_lod_fade(fade(k)));
        r.set_alpha_cutoff(cutoff);
        if k % 2 == 0 {
            r.draw_model_matrix(CARD, &m, Material::VertexLit, &params);
        } else {
            r.draw_model_instances(CARD, &[Instance::new(m)], &params);
        }
    }
    r.set_lod_fade(None);
    r.set_alpha_cutoff(None);
    r.end_frame();
    r.read_offscreen()
}

fn textured(texture: SpriteId) -> ModelParams {
    ModelParams {
        texture: Some(texture),
        ..ModelParams::DEFAULT
    }
}

fn no_fade(_: usize) -> Option<LodFade> {
    None
}

fn fading(k: usize) -> Option<LodFade> {
    Some(LodFade {
        amount: 60 + (k % 4) as u8 * 45,
        out: k % 3 == 0,
    })
}

/// The GPU's frame is the CPU's, and evidence of both is kept.
fn oracle(r: &mut PcRenderer, name: &str, draw: impl FnMut(&mut PcRenderer) -> Vec<u8>) {
    let diff = tnl_oracle::compare(r, draw).expect("the GPU path");
    let (dw, dh, side) = diff.side_by_side();
    save(&format!("{name}_gpu_cpu.png"), dw, dh, &side);
    assert!(diff.gpu_draws > 20, "{name}: {}", diff.gpu_draws);
    diff.assert_within(name);
}

#[test]
fn a_swaying_cutout_card_keeps_its_pixels() {
    let _g = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let shot =
        |r: &mut PcRenderer, wind| cards(r, wind, textured(MASK), Some(0.5), |_| 0.4, no_fade);
    let still = shot(&mut r, None);
    oracle(&mut r, "cutout", |r| shot(r, Some(WIND)));
    let moved = changed(&shot(&mut r, Some(WIND)), &still);
    assert!(moved > 0.01, "the wind moved only {moved}");
}

#[test]
fn a_change_of_level_does_not_read_as_sway() {
    let _g = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    // Still cards in a change of level: the wind is not theirs.
    let still =
        |r: &mut PcRenderer, wind| cards(r, wind, ModelParams::DEFAULT, None, |_| 0.0, fading);
    let calm = still(&mut r, None);
    let blown = still(&mut r, Some(WIND));
    assert!(changed(&blown, &calm) == 0.0, "a still card moved");
    oracle(&mut r, "fading", |r| still(r, Some(WIND)));
    // Swaying ones in a change of level: both at once.
    oracle(&mut r, "fading_sway", |r| {
        let sway = |k: usize| (k % 5) as f32 * 0.25;
        cards(r, Some(WIND), ModelParams::DEFAULT, None, sway, fading)
    });
}

#[test]
fn a_detail_layer_sways_as_the_cpu_draws_it() {
    let _g = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    for scale_log2 in 0..=DetailTexture::MAX_SCALE_LOG2 {
        let params = ModelParams {
            detail: Some(DetailTexture::new(GRAIN, scale_log2)),
            ..textured(STRIPES)
        };
        let shot = |r: &mut PcRenderer, p| cards(r, Some(WIND), p, None, |_| 1.0, no_fade);
        oracle(&mut r, &format!("detail{scale_log2}"), |r| shot(r, params));
        let without = shot(&mut r, textured(STRIPES));
        let share = changed(&shot(&mut r, params), &without);
        assert!(share > 0.01, "the detail shows in only {share}");
    }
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

/// The blade with a flutter mask (`FLUT`): `leaf` of each vertex, 0..=254.
fn masked(leaf: impl Fn(usize) -> u8) -> Vec<u8> {
    let mut b = blade();
    per_vertex(&mut b, b"FLUT", leaf);
    b
}

fn per_vertex(blob: &mut Vec<u8>, tag: &[u8; 4], value: impl Fn(usize) -> u8) {
    let n = Mesh::from_tmdl(blob).unwrap().vertex_count;
    blob.extend_from_slice(tag);
    blob.extend_from_slice(&(n as u32).to_le_bytes());
    blob.extend((0..n).map(value));
}

/// The flutter mask (issue #374): the GPU shakes what the model says as the
/// CPU reference does, a mask of zero holds still but for the lean, and it
/// is not the height's rule.
#[test]
fn a_flutter_mask_says_what_shakes_on_both_paths() {
    let _g = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    const STIFF: ModelId = ModelId(77);
    const LOOSE: ModelId = ModelId(78);
    r.upload_mesh(STIFF, masked(|_| 0));
    // Every other segment, and half as much near the root.
    let loose = |i: usize| {
        if i < 6 {
            127
        } else {
            254 * ((i / 2) % 2) as u8
        }
    };
    r.upload_mesh(LOOSE, masked(loose));
    assert_eq!(Mesh::from_tmdl(&masked(|_| 9)).unwrap().flutter(3), Some(9));
    assert_eq!(Mesh::from_tmdl(&blade()).unwrap().flutter(3), None);
    // (A gale of shake, so that the mask shows in the picture.)
    let wind = Wind {
        flutter: 0.15,
        ..WIND
    };
    let mut frames = Vec::new();
    for (name, model) in [("stiff", STIFF), ("loose", LOOSE), ("plain", BLADE)] {
        let shot = Shot {
            wind: Some(wind),
            blade: model,
            ..BLOWN
        };
        let diff = tnl_oracle::compare(&mut r, |r| draw(r, shot)).expect("the GPU path");
        assert!(diff.gpu_draws > 40, "{name}: {}", diff.gpu_draws);
        let (dw, dh, side) = diff.side_by_side();
        save(&format!("flutter_{name}_gpu_cpu.png"), dw, dh, &side);
        diff.assert_within(name);
        frames.push(diff.gpu);
    }
    for (a, b, what) in [(0, 2, "stiff"), (1, 2, "loose"), (0, 1, "the two masks")] {
        let share = changed(&frames[a], &frames[b]);
        assert!(share > 0.005, "{what}: only {share} differs");
    }
    // A march's shares (`RLFW`, issue #368) ride beside the mask in the
    // vertex: neither is read as the other.
    for (name, mut mesh, same) in [
        ("loose", masked(loose), &frames[1]),
        ("plain", blade(), &frames[2]),
    ] {
        per_vertex(&mut mesh, b"RLFW", |i| (i * 37 % 256) as u8);
        r.upload_mesh(ModelId(79), mesh);
        let shot = Shot {
            wind: Some(wind),
            blade: ModelId(79),
            ..BLOWN
        };
        let diff = tnl_oracle::compare(&mut r, |r| draw(r, shot)).expect("the GPU path");
        assert!(&diff.gpu == same, "{name}: shares moved the blade");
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
    // One map, then the sun's in cascades, which are kept between frames
    // and drawn again only for what changed: the wind has to be seen.
    for cascades in [1, 3] {
        bend(&mut r, cascades);
    }
}

fn bend(r: &mut PcRenderer, cascades: u8) {
    let shadowed = |wind: Option<Wind>, cast| Shot {
        wind,
        sway: 1.0,
        shadows: true,
        cascades,
        instanced: true,
        cast,
        ..STILL
    };
    // The shadow's pixels: with casting and without, the rest the same.
    let mut masks = Vec::new();
    for wind in [None, Some(WIND)] {
        let with = draw(r, shadowed(wind, ShadowCast::Mesh));
        if cascades == 1 {
            assert_eq!(r.frame_times().shadow_maps, 1);
        } else {
            assert!(r.frame_times().cascades_drawn > 0, "the wind draws maps");
        }
        let without = draw(r, shadowed(wind, ShadowCast::None));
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
    // The wind comes over kept maps, with nothing else drawn between: the
    // picture is the one of maps drawn anew. (The second frame is for the
    // far map, which waits its turn.)
    for _ in 0..2 {
        draw(r, shadowed(None, ShadowCast::Mesh));
    }
    draw(r, shot);
    let kept = draw(r, shot);
    draw(r, shadowed(Some(WIND), ShadowCast::None));
    draw(r, shot);
    let fresh = draw(r, shot);
    let stale = kept
        .as_chunks::<4>()
        .0
        .iter()
        .zip(fresh.as_chunks::<4>().0)
        .filter(|(a, b)| (0..3).any(|k| a[k].abs_diff(b[k]) > 8))
        .count();
    assert!(
        stale <= 40,
        "{cascades} maps: {stale} pixels of a still shadow"
    );
    let diff = tnl_oracle::compare(r, |r| draw(r, shot)).expect("the GPU path");
    let (dw, dh, side) = diff.side_by_side();
    save(&format!("shadows_gpu_cpu_{cascades}.png"), dw, dh, &side);
    diff.assert_within("shadows");
}

/// A stretched or mirrored plant is placed in the world before the CPU path
/// bends it; it still sways from its own root, not from the world's origin.
#[test]
fn a_stretched_or_mirrored_plant_sways_from_its_own_root() {
    let _g = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    const LEAVES: ModelId = ModelId(77);
    r.upload_mesh(LEAVES, masked(|i| (i * 37 % 255) as u8));
    for (name, model, [x, y, z]) in [
        ("sway_stretched", BLADE, [1.0, 1.7, 1.0]),
        ("sway_mirrored", BLADE, [-1.0, 1.0, 1.0]),
        ("sway_mirrored_masked", LEAVES, [-1.0, 1.0, 1.0]),
    ] {
        // Rooted well above the origin: a root taken there bends them more.
        let copies: Vec<Instance> = places()
            .iter()
            .map(|m| {
                let at = |t, s| Mat34::from_trs(t, Quat::IDENTITY, s);
                let up = at(Vec3::new(0.0, 0.5, 0.0), Vec3::new(1.0, 1.0, 1.0));
                let scale = at(Vec3::ZERO, Vec3::new(x, y, z));
                Instance::new(up.mul(m).mul(&scale))
            })
            .collect();
        let shot = |r: &mut PcRenderer, wind: Option<&Wind>| {
            r.begin_frame(Color::rgb(30, 40, 60));
            r.set_camera(&Camera3 {
                eye: Vec3::new(0.0, 2.4, -3.8),
                target: Vec3::new(0.0, 1.0, 0.4),
                fov_y: 55f32.to_radians(),
                ..Camera3::DEFAULT
            });
            r.set_light(&Light::DEFAULT);
            r.set_wind(1.5, wind);
            r.set_sway(1.0);
            let params = ModelParams {
                double_sided: true,
                ..ModelParams::DEFAULT
            };
            for i in &copies {
                r.draw_model_matrix(model, &i.matrix, Material::VertexLit, &params);
            }
            r.end_frame();
            r.read_offscreen()
        };
        oracle(&mut r, name, |r| shot(r, Some(&WIND)));
        let moved = changed(&shot(&mut r, Some(&WIND)), &shot(&mut r, None));
        assert!(moved > 0.01, "{name}: the wind moved only {moved}");
    }
}

/// Under the linear-light tier (issue #374), GPU T&L wind sway and flutter
/// match the CPU reference within `tnl_oracle`, single and instanced, with
/// sun shadows too.
#[test]
fn in_linear_light_the_gpu_sways_as_the_cpu_reference_does() {
    let _g = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    const LOOSE: ModelId = ModelId(80);
    r.upload_mesh(
        LOOSE,
        masked(|i| if i < 4 { 90 } else { 240 * ((i / 2) % 2) as u8 }),
    );
    let linear_still = draw(
        &mut r,
        Shot {
            linear: true,
            ..STILL
        },
    );
    let base_still = draw(&mut r, STILL);
    assert!(
        changed(&linear_still, &base_still) > 0.02,
        "linear light drew the base tier's picture"
    );
    for (name, shot) in [
        (
            "linear_lit",
            Shot {
                linear: true,
                ..BLOWN
            },
        ),
        (
            "linear_instanced",
            Shot {
                linear: true,
                instanced: true,
                ..BLOWN
            },
        ),
        (
            "linear_flutter",
            Shot {
                linear: true,
                instanced: true,
                blade: LOOSE,
                wind: Some(Wind {
                    flutter: 0.12,
                    ..WIND
                }),
                ..BLOWN
            },
        ),
        (
            "linear_shadowed",
            Shot {
                linear: true,
                instanced: true,
                shadows: true,
                cast: ShadowCast::Mesh,
                ..BLOWN
            },
        ),
    ] {
        let diff = tnl_oracle::compare(&mut r, |r| draw(r, shot)).expect("the GPU path");
        assert!(diff.gpu_draws > 40, "{name}: {}", diff.gpu_draws);
        let (dw, dh, side) = diff.side_by_side();
        save(&format!("{name}_gpu_cpu.png"), dw, dh, &side);
        diff.assert_within(name);
        let moved = changed(&diff.gpu, &linear_still);
        assert!(moved > 0.02, "{name}: the wind moved only {moved}");
    }
}
