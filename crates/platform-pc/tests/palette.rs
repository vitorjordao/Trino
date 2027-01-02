//! Surface palettes on the PC renderer (issue #367, ADR 0123): every pixel of
//! a triangle is what `trino_core::palette` says, on both T&L paths; ten
//! tinted copies are one draw; a 33rd set of tints is counted; the console
//! profiles draw the vertex colors. GPU-gated like the goldens.

mod common;
#[path = "common/palette_data.rs"]
mod palette_data;
#[path = "common/surface_ref.rs"]
mod surface_ref;

use common::{headless, model, px};
use palette_data::*;
use trino_asset_pipeline::{Pivot, Primitive, Shape};
use trino_core::debug_view::density_of;
use trino_core::lit::LinearLight;
use trino_core::palette::{PalettePoint, PaletteTexel, SurfacePalette, array_layers};
use trino_core::render3d::Camera3;
use trino_core::{
    BillboardParams, Color, DebugView, Instance, LayersId, Light, LinearPasses, LodFade, Mat34,
    Material, ModelId, ModelParams, PaletteRef, Parallax, PostSettings, PrecompileRequest,
    QualitySettings, Rect, Renderer, Shading, Surface, SurfaceSetting, Vec2, Vec3,
};
use trino_core::{ShadowCast, ShadowSettings};
use trino_platform_pc::renderer::MemoryPolicy;
use trino_platform_pc::{PaletteArray, PcRenderer, SimProfile};

const SIZE: (u32, u32) = (240, 160);
fn camera() -> Camera3 {
    Camera3 {
        eye: Vec3::new(0.0, 0.0, -2.4),
        target: Vec3::ZERO,
        fov_y: 52f32.to_radians(),
        ..Camera3::DEFAULT
    }
}

fn params() -> ModelParams {
    ModelParams {
        shading: Shading::Unlit,
        double_sided: true,
        ..ModelParams::DEFAULT
    }
}

/// One GPU test at a time, and Mesa's software filter exact (CI's Linux).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let held = GPU.lock().unwrap_or_else(|e| e.into_inner());
    surface_ref::exact_filters();
    held
}

fn renderer(profile: SimProfile) -> Option<PcRenderer> {
    let mut r = headless(profile)?;
    if profile == SimProfile::Native {
        r.set_internal_size(SIZE.0, SIZE.1);
    }
    upload(&mut r);
    Some(r)
}

fn frame(r: &mut PcRenderer, draw: impl FnOnce(&mut PcRenderer)) -> Vec<u8> {
    r.begin_frame(Color::BLACK);
    r.set_camera(&camera());
    draw(r);
    r.end_frame();
    r.read_offscreen()
}

/// The pixels well inside the triangle, each with its weights.
fn inside() -> Vec<(u32, u32, [f32; 3])> {
    inside_of(&camera())
}

/// [`inside`], seen by `camera`.
fn inside_of(camera: &Camera3) -> Vec<(u32, u32, [f32; 3])> {
    let screen = Vec2::new(SIZE.0 as f32, SIZE.1 as f32);
    let [a, b, c] = CORNERS.map(|p| {
        let p = Vec3::new(p[0], p[1], p[2]);
        camera.world_to_screen(p, screen).expect("in front")
    });
    let area = |a: Vec2, b: Vec2, p: Vec2| (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
    let whole = area(a, b, c);
    let mut out = Vec::new();
    for y in 0..SIZE.1 {
        for x in 0..SIZE.0 {
            let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            let w = [area(b, c, p), area(c, a, p), area(a, b, p)].map(|v| v / whole);
            if w.iter().all(|&w| w > 0.02) {
                out.push((x, y, w));
            }
        }
    }
    assert!(out.len() > 4000, "{} pixels", out.len());
    out
}

/// What the reference says of a pixel.
fn expected(entries: [u8; 3], tints: [Color; 4], bary: [f32; 3]) -> [u8; 3] {
    let bytes = table(SIDE);
    let palette = SurfacePalette::parse(&bytes).expect("a whole table");
    let at = PalettePoint {
        entries,
        bary,
        uv: [0.0; 2],
        world: [0.0; 3],
        normal: [0.0, 0.0, -1.0],
        dirt: 0.0,
        occlusion: 1.0,
    };
    let sample = |e: u8, _| {
        let [r, g, b] = COLORS[e as usize];
        PaletteTexel {
            color: [r, g, b].map(|v| f32::from(v) / 255.0),
            maps: MAPS.map(|v| f32::from(v) / 255.0),
        }
    };
    let shade = palette.shade(&at, tints, sample, |_| [1.0; 4]);
    shade.color.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
}

fn check(frame: &[u8], entries: [u8; 3], tints: [Color; 4], what: &str) {
    let mut worst = 0;
    for (x, y, w) in inside() {
        let got = px(frame, SIZE.0, x, y);
        let want = expected(entries, tints, w);
        let off = (0..3).map(|k| got[k].abs_diff(want[k])).max().unwrap_or(0);
        worst = worst.max(off);
    }
    assert!(worst <= 2, "{what}: {worst} steps of 255 off the reference");
}

#[test]
fn every_pixel_is_the_reference_on_both_paths() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let white = [Color::WHITE; 4];
    let green = [
        Color::rgb(40, 250, 90),
        Color::WHITE,
        Color::WHITE,
        Color::WHITE,
    ];
    let cases = [[0, 1, 2], [0, 2, 2], [1, 1, 1], [2, 0, 1]];
    for (k, entries) in cases.into_iter().enumerate() {
        let id = model(&format!("models/tri{k}"));
        r.upload_mesh(id, mesh(entries));
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            for tints in [white, green] {
                let p = ModelParams {
                    palette: (tints != white).then_some(tints),
                    ..params()
                };
                let f = frame(&mut r, |r| {
                    r.draw_model_matrix(id, &Mat34::IDENTITY, Material::VertexLit, &p);
                });
                assert_eq!(r.stats().tnl.pc_gpu_draws > 0, hw);
                check(&f, entries, tints, &format!("{entries:?}, hardware {hw}"));
            }
        }
    }
}

/// The debug views read a palette draw as its light does (`fs_view` in
/// `debug_view_palette.wgsl`), on both paths: the albedo is the reference's,
/// nothing is occluded, and every view draws.
#[test]
fn a_debug_view_reads_a_palette_as_the_light_does() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let entries = [0, 1, 2];
    let tints = [
        Color::rgb(40, 250, 90),
        Color::WHITE,
        Color::WHITE,
        Color::WHITE,
    ];
    let p = ModelParams {
        palette: Some(tints),
        ..params()
    };
    let id = model("models/viewed");
    r.upload_mesh(id, mesh(entries));
    let draw = |r: &mut PcRenderer| {
        frame(r, |r| {
            r.draw_model_matrix(id, &Mat34::IDENTITY, Material::VertexLit, &p);
        })
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for view in DebugView::active() {
            assert!(r.set_debug_view(view));
            draw(&mut r);
        }
        assert!(r.set_debug_view(DebugView::Base));
        draw(&mut r);
        let albedo = r.read_view_values().expect("a view's values");
        assert!(r.set_debug_view(DebugView::Occlusion));
        draw(&mut r);
        let occlusion = r.read_view_values().expect("a view's values");
        let mut worst = 0;
        for (x, y, w) in inside() {
            let at = (y * SIZE.0 + x) as usize;
            let want = expected(entries, tints, w);
            for k in 0..3 {
                let got = (albedo[at][k] * 255.0 + 0.5) as u8;
                worst = worst.max(got.abs_diff(want[k]));
            }
            assert!(
                occlusion[at][0] > 0.99,
                "hardware {hw}: {:?}",
                occlusion[at]
            );
        }
        assert!(worst <= 2, "hardware {hw}: albedo {worst} steps of 255 off");
    }
    // `masks` is what the corners paint: the first two corners' weights and
    // the dirt; `occlusion` is the corners' own.
    let (dirt, open) = ([0, 128, 255], [255, 192, 64]);
    r.upload_mesh(id, painted_mesh(entries, dirt, open));
    let painted =
        |w: [f32; 3], v: [u8; 3]| -> f32 { (0..3).map(|k| w[k] * f32::from(v[k]) / 255.0).sum() };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        assert!(r.set_debug_view(DebugView::Masks));
        draw(&mut r);
        let masks = r.read_view_values().expect("a view's values");
        assert!(r.set_debug_view(DebugView::Occlusion));
        draw(&mut r);
        let occlusion = r.read_view_values().expect("a view's values");
        for (x, y, w) in inside() {
            let at = (y * SIZE.0 + x) as usize;
            let want = [w[0], w[1], painted(w, dirt)];
            for k in 0..3 {
                assert!(
                    (masks[at][k] - want[k]).abs() < 0.01,
                    "hardware {hw} at {x},{y}: masks {:?}, painted {want:?}",
                    masks[at]
                );
            }
            let want = painted(w, open);
            assert!(
                (occlusion[at][0] - want).abs() < 0.01,
                "hardware {hw} at {x},{y}: occlusion {:?}, painted {want}",
                occlusion[at]
            );
        }
    }
}

fn near(a: &[u8], b: &[u8]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 2)
}

/// A change of level between a palette draw and another mesh of the palette,
/// a mesh without one or an impostor leaves no hole: both dissolve, by the
/// pattern of `LodFade::has`, on both T&L paths and tiers.
#[test]
fn a_change_of_level_shares_the_pixels_with_a_palette_draw() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let [tri, other, plain] = ["models/tri", "models/other", "models/plain"].map(model);
    r.upload_mesh(tri, mesh([2, 2, 2]));
    r.upload_mesh(other, mesh([0, 0, 0]));
    let mut bare = mesh([0, 0, 0]);
    bare.truncate(bare.len() - 28);
    r.upload_mesh(plain, bare);
    let card = trino_core::SpriteId(6000);
    r.upload_sprite(
        card,
        SIDE,
        SIDE,
        &[20, 200, 40, 255].repeat((SIDE * SIDE) as usize),
    );
    let impostor = BillboardParams {
        size: Vec2::new(4.0, 4.0),
        ..BillboardParams::DEFAULT
    };
    let lit = ModelParams {
        double_sided: true,
        ..ModelParams::DEFAULT
    };
    // A texture of soft alpha on the level that goes: a palette's surfaces
    // stand for it, so the draw dissolves and does not fade.
    let soft = trino_core::SpriteId(6002);
    r.upload_sprite(
        soft,
        SIDE,
        SIDE,
        &[255, 255, 255, 128].repeat((SIDE * SIDE) as usize),
    );
    for (hw, linear) in [(false, false), (true, false), (false, true), (true, true)] {
        r.set_hw_tnl(hw);
        let light = linear.then_some(LinearLight::DEFAULT);
        for to in ["a palette", "no palette", "an impostor"] {
            for (instanced, skin) in [
                (false, None),
                (true, None),
                (false, Some(soft)),
                (true, Some(soft)),
            ] {
                // The palette draw is the level that goes, `to` the one that
                // comes; `None` is no change, each level alone.
                let mut shot = |go: Option<LodFade>, come: Option<LodFade>| {
                    frame(&mut r, |r| {
                        r.set_linear_light(light.as_ref());
                        let put = |r: &mut PcRenderer, id: ModelId| {
                            let texture = skin.filter(|_| id == tri);
                            let lit = ModelParams { texture, ..lit };
                            if instanced {
                                let one = [Instance::new(Mat34::IDENTITY)];
                                r.draw_model_instances_with(id, &one, &[], &lit);
                            } else {
                                let at = Mat34::IDENTITY;
                                r.draw_model_matrix(id, &at, Material::VertexLit, &lit);
                            }
                        };
                        if let Some(fade) = go {
                            assert!(r.set_lod_fade(Some(fade)) || fade.amount == 0);
                            put(r, tri);
                        }
                        if let Some(fade) = come {
                            r.set_lod_fade(Some(fade));
                            match to {
                                "a palette" => put(r, other),
                                "no palette" => put(r, plain),
                                _ => r.draw_billboard(card, Vec3::ZERO, &impostor),
                            }
                        }
                        r.set_lod_fade(None);
                    })
                };
                let alone = |out| Some(LodFade { amount: 0, out });
                let whole = |out| Some(LodFade { amount: 255, out });
                let from = shot(alone(true), None);
                let onto = shot(None, whole(false));
                for amount in [40, 128, 220] {
                    let fade = |out| Some(LodFade { amount, out });
                    let both = shot(fade(true), fade(false));
                    let mut counts = [0, 0];
                    for (x, y, _) in inside() {
                        let comes = fade(false).is_some_and(|f| f.has(x, y));
                        let want = px(if comes { &onto } else { &from }, SIZE.0, x, y);
                        let got = px(&both, SIZE.0, x, y);
                        assert!(
                            near(&got[..3], &want[..3]),
                            "hw {hw}, linear {linear}, to {to}, instanced {instanced}, \
                             skin {skin:?}, amount {amount} at ({x}, {y}): {got:?} for {want:?}"
                        );
                        counts[usize::from(comes)] += 1;
                    }
                    assert!(counts.iter().all(|&n| n > 0), "{counts:?}");
                }
            }
        }
    }
}

#[test]
fn tinted_copies_are_one_draw_and_a_33rd_set_is_counted() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let tri = model("models/tri");
    r.upload_mesh(tri, mesh([1, 1, 1]));
    r.set_hw_tnl(true);
    let tint = |i: u8| {
        let c = Color::rgb(40 + i * 6, 255 - i * 6, 128);
        [c, Color::WHITE, Color::WHITE, Color::WHITE]
    };
    let copies = |n: u8| {
        let instances: Vec<Instance> = (0..n)
            .map(|i| Instance {
                palette_index: i + 1,
                ..Instance::new(Mat34::IDENTITY)
            })
            .collect();
        let palettes: Vec<[Color; 4]> = (0..n).map(tint).collect();
        (instances, palettes)
    };
    let draw = |r: &mut PcRenderer, n: u8| {
        let (instances, palettes) = copies(n);
        frame(r, |r| {
            r.draw_model_instances_with(tri, &instances, &palettes, &params());
        })
    };
    draw(&mut r, 1);
    let one = r.frame_times().draw_calls;
    // The last copy is on top only by depth order, all being one triangle:
    // each set is checked alone below.
    draw(&mut r, 10);
    assert_eq!(r.frame_times().draw_calls, one, "ten tints, one draw");
    assert_eq!(r.frame_times().palette_tints_refused, 0);
    // Against ten materials (issue #367): ten textures over the same ten
    // copies are a draw a texture.
    let (instances, _) = copies(10);
    let materials: Vec<_> = (0..10u32)
        .map(|i| {
            let texture = trino_core::SpriteId(7000 + i);
            r.upload_sprite(texture, SIDE, SIDE, &[128; (SIDE * SIDE * 4) as usize]);
            // A house of ten materials is a part a material, with no palette
            // in it (the `SURF` section is the mesh's last 28 bytes).
            let mesh_id = model(&format!("models/material-{i}"));
            let mut plain = mesh([1, 1, 1]);
            plain.truncate(plain.len() - 28);
            r.upload_mesh(mesh_id, plain);
            (mesh_id, texture)
        })
        .collect();
    frame(&mut r, |r| {
        for (mesh_id, texture) in &materials {
            let p = ModelParams {
                texture: Some(*texture),
                ..params()
            };
            r.draw_model_instances(*mesh_id, &instances, &p);
        }
    });
    let ten = r.frame_times().draw_calls;
    eprintln!("ten tinted copies: {one} draw with a palette, {ten} with ten materials");
    assert_eq!(ten, one * 10);
    for i in [0u8, 9] {
        let p = ModelParams {
            palette: Some(tint(i)),
            ..params()
        };
        let f = frame(&mut r, |r| {
            r.draw_model_matrix(tri, &Mat34::IDENTITY, Material::VertexLit, &p);
        });
        check(&f, [1, 1, 1], tint(i), "a copy's own tint");
    }
    // Set 0 is the file's: 31 more fit, and the 32nd color past it does not.
    draw(&mut r, 31);
    assert_eq!(r.frame_times().palette_tints_refused, 0);
    draw(&mut r, 33);
    assert_eq!(r.frame_times().palette_tints_refused, 2);
}

/// A palette draw the frame has no light set for takes its surfaces' mean
/// color, in its own tints: by matrix and instanced, the mesh walked once.
#[test]
fn a_refused_draw_takes_the_surfaces_mean_color() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let tri = model("models/tri");
    r.upload_mesh(tri, mesh([1, 1, 1]));
    let tints = [Color::rgb(255, 128, 64); 4];
    let table = table(SIDE);
    let entry = SurfacePalette::parse(&table)
        .expect("a whole table")
        .entry(1)
        .expect("entry 1");
    let group = match entry.tint {
        0 => Color::WHITE,
        t => tints[usize::from(t - 1)],
    };
    let mean = [entry.mean.r, entry.mean.g, entry.mean.b];
    let want: [u8; 3] = core::array::from_fn(|k| {
        let by = [group.r, group.g, group.b][k];
        ((u32::from(mean[k]) * u32::from(by) + 127) / 255) as u8
    });
    assert!(want.iter().any(|&v| v < 200), "no white: {want:?}");
    let mut walked = 0;
    for (hw, instanced) in [(true, false), (false, false), (true, true), (false, true)] {
        r.set_hw_tnl(hw);
        let f = frame(&mut r, |r| {
            // Each light its own set, until none is left.
            for i in 0..600 {
                r.set_light(&Light {
                    ambient: i as f32 / 600.0,
                    ..Light::DEFAULT
                });
                let mut behind = Mat34::IDENTITY;
                behind.m[2][3] = 0.2;
                r.draw_model_matrix(tri, &behind, Material::VertexLit, &params());
            }
            let p = ModelParams {
                palette: Some(tints),
                ..params()
            };
            match instanced {
                true => {
                    let one = [Instance::new(Mat34::IDENTITY)];
                    r.draw_model_instances(tri, &one, &p);
                }
                false => r.draw_model_matrix(tri, &Mat34::IDENTITY, Material::VertexLit, &p),
            }
        });
        assert!(r.frame_times().light_refused > 0, "no set ran out");
        walked += r.frame_times().palette_means;
        for (x, y, _) in inside() {
            let got = px(&f, SIZE.0, x, y);
            let off = (0..3).map(|k| got[k].abs_diff(want[k])).max().unwrap_or(0);
            assert!(
                off <= 2,
                "hw {hw}, instanced {instanced} at {x},{y}: {got:?} vs {want:?}"
            );
        }
    }
    assert_eq!(walked, 1, "four frames of one mesh and palette");
    // The mesh again with other surfaces: walked again.
    r.upload_mesh(tri, mesh([0, 0, 0]));
    frame(&mut r, |r| {
        for i in 0..600 {
            r.set_light(&Light {
                ambient: i as f32 / 600.0,
                ..Light::DEFAULT
            });
            r.draw_model_matrix(tri, &Mat34::IDENTITY, Material::VertexLit, &params());
        }
    });
    assert_eq!(r.frame_times().palette_means, 1);
}

#[test]
fn a_console_profile_draws_the_vertex_colors() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::N64) else {
        return;
    };
    let tri = model("models/tri");
    r.upload_mesh(tri, mesh([0, 0, 0]));
    let f = frame(&mut r, |r| {
        r.draw_model_matrix(tri, &Mat34::IDENTITY, Material::VertexLit, &params());
    });
    let (w, h) = r.internal_size();
    let center = px(&f, w, w / 2, h / 2);
    assert!(
        center[0] > 240 && center[1] > 240 && center[2] > 240,
        "{center:?}"
    );
}

/// Brick's height: high faces and low mortar, in `SIDE`-texel layers.
/// Running bond over [`BRICKS`] texels: bricks of 7 × 3 in mortar one
/// texel wide.
fn brick(x: u32, y: u32) -> bool {
    y % 4 != 0 && (x + y / 4 * 4) % 8 != 0
}

/// Texels a side of the border test's layers.
const BRICKS: u32 = 32;

/// Plaster (surface 0) meets brick (surface 1): the damaged border follows
/// the brick's heights, faces showing through before the mortar.
#[test]
fn the_border_follows_the_next_entrys_height() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let layers = array_layers(COLORS.len());
    r.upload_palette(id(), &table(BRICKS))
        .expect("a whole table");
    let texels = |f: &dyn Fn(u32, u32) -> [u8; 4]| -> Vec<u8> {
        (0..BRICKS * BRICKS)
            .flat_map(|i| f(i % BRICKS, i / BRICKS))
            .collect()
    };
    let colors: Vec<Vec<u8>> = (0..layers)
        .map(|i| {
            let [r, g, b] = COLORS[i.min(COLORS.len() - 1)];
            texels(&|_, _| [r, g, b, 255])
        })
        .collect();
    let maps: Vec<Vec<u8>> = (0..layers)
        .map(|i| {
            texels(&|x, y| {
                let height = match i {
                    1 if brick(x, y) => 255,
                    1 => 0,
                    _ => 128,
                };
                [128, 128, 255, height]
            })
        })
        .collect();
    for (which, data) in [(PaletteArray::Color, colors), (PaletteArray::Maps, maps)] {
        let levels: Vec<[&[u8]; 1]> = data.iter().map(|l| [l.as_slice()]).collect();
        let refs: Vec<&[&[u8]]> = levels.iter().map(|l| l.as_slice()).collect();
        assert!(r.upload_palette_layers(id(), which, None, &refs));
    }
    let tri = model("models/border");
    r.upload_mesh(tri, mesh([0, 1, 1]));
    let mut frames = Vec::new();
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        frames.push(frame(&mut r, |r| {
            r.draw_model_matrix(tri, &Mat34::IDENTITY, Material::VertexLit, &params());
        }));
    }
    // Along the blend, some columns show brick where others at the same
    // height still show plaster.
    let mixed = inside()
        .iter()
        .filter(|(_, _, w)| (0.4..0.6).contains(&w[0]))
        .map(|&(x, y, _)| px(&frames[0], SIZE.0, x, y))
        .fold([0usize; 2], |mut n, p| {
            let far = |c: [u8; 3]| (0..3).map(|k| u32::from(p[k].abs_diff(c[k]))).sum::<u32>();
            n[usize::from(far(COLORS[1]) < far(COLORS[0]))] += 1;
            n
        });
    assert!(
        mixed[0] > 50 && mixed[1] > 50,
        "both surfaces in the band: {mixed:?}"
    );
    golden(&frames[0], "palette_border");
    // The CPU path is held to the same picture, and never writes it.
    compare(&frames[1], "palette_border");
}

fn golden_path(name: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../tests/golden/pc/{name}.png"))
}

/// Compare with `tests/golden/pc/<name>.png` (`TRINO_BLESS=1` writes it).
fn golden(frame: &[u8], name: &str) {
    if std::env::var("TRINO_BLESS").as_deref() == Ok("1") {
        common::write_png(&golden_path(name), SIZE.0, SIZE.1, frame);
    }
    compare(frame, name);
}

fn compare(frame: &[u8], name: &str) {
    let file =
        std::fs::File::open(golden_path(name)).expect("the golden (TRINO_BLESS=1 writes it)");
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .expect("a PNG");
    let mut want = vec![0; reader.output_buffer_size().expect("its size")];
    reader.next_frame(&mut want).expect("its pixels");
    let far = (frame.as_chunks::<4>().0.iter())
        .zip(want.as_chunks::<4>().0)
        .filter(|(a, b)| (0..3).any(|k| a[k].abs_diff(b[k]) > 2))
        .count();
    assert!(far <= 120, "{name}: {far} pixels off the golden");
}

/// What `TRINO_FRAME pipes=` counts: a renderer without a palette builds none
/// of a palette's pipelines, and warming up after one is loaded builds them,
/// so the frame that draws it builds none.
#[test]
fn a_palettes_pipelines_are_built_once_one_is_loaded() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    r.set_internal_size(SIZE.0, SIZE.1);
    let total = |r: &PcRenderer| {
        let c = r.pipeline_counts();
        c.render_thread + c.precompiled
    };
    r.precompile(&PrecompileRequest::EVERYTHING.blocking());
    frame(&mut r, |_| {});
    let without = total(&r);
    upload(&mut r);
    r.precompile(&PrecompileRequest::EVERYTHING.blocking());
    let warmed = total(&r);
    let id = model("models/warmed");
    r.upload_mesh(id, mesh([0, 1, 2]));
    frame(&mut r, |r| {
        r.draw_model_matrix(id, &Mat34::IDENTITY, Material::VertexLit, &params());
    });
    eprintln!(
        "pipes without a palette {without}, warmed with one {warmed}, after its frame {}",
        total(&r)
    );
    assert!(warmed > without, "no palette pipeline was warmed");
    assert_eq!(
        total(&r),
        warmed,
        "the palette's first frame built pipelines"
    );
}

/// A palette loaded after the first data map (a group, later) has its
/// pipelines warmed too: what was asked is asked again, with no new request.
#[test]
fn a_palette_loaded_after_a_data_map_is_warmed_too() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    r.set_internal_size(SIZE.0, SIZE.1);
    let total = |r: &PcRenderer| {
        let c = r.pipeline_counts();
        c.render_thread + c.precompiled
    };
    r.precompile(&PrecompileRequest::EVERYTHING.blocking());
    r.note_data_map();
    frame(&mut r, |_| {});
    let before = total(&r);
    upload(&mut r);
    let warmed = total(&r);
    assert!(warmed > before, "no palette pipeline was warmed");
    let id = model("models/late");
    r.upload_mesh(id, mesh([0, 1, 2]));
    frame(&mut r, |r| {
        r.draw_model_matrix(id, &Mat34::IDENTITY, Material::VertexLit, &params());
    });
    assert_eq!(
        total(&r),
        warmed,
        "the palette's first frame built pipelines"
    );
}

/// A palette's two arrays are video memory (`PcRenderer::video_memory`).
#[test]
fn a_palettes_arrays_are_in_the_video_memory() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let before = r.video_memory().textures;
    upload(&mut r);
    let layers = array_layers(COLORS.len()) as u64;
    let held = r.video_memory().textures - before;
    // The arrays, and the white texel the first palette makes sure of.
    assert_eq!(held, 2 * layers * u64::from(SIDE * SIDE) * 4 + 4);
}

/// Entries 0 and 3 meeting on an edge (issue #367): the pixels between them
/// are a mix of the two alone, nothing of entries 1 and 2, which are all
/// green.
#[test]
fn entries_0_and_3_meet_with_no_trace_of_1_and_2() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    r.set_internal_size(SIZE.0, SIZE.1);
    let colors = [[220, 0, 0], [0, 255, 0], [0, 255, 255], [0, 0, 220]];
    upload_of(&mut r, &colors);
    let tri = model("models/tri");
    for entries in [[0, 3, 0], [3, 0, 3]] {
        r.upload_mesh(tri, mesh(entries));
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let f = frame(&mut r, |r| {
                r.draw_model_matrix(tri, &Mat34::IDENTITY, Material::VertexLit, &params());
            });
            let (mut red, mut blue) = (0, 0);
            for (x, y, _) in inside() {
                let got = px(&f, SIZE.0, x, y);
                assert!(got[1] <= 2, "hw {hw} {entries:?} at {x},{y}: {got:?}");
                red += u32::from(got[0] > 200 && got[2] < 20);
                blue += u32::from(got[2] > 200 && got[0] < 20);
            }
            assert!(red > 500 && blue > 500, "{red} red, {blue} blue");
        }
    }
}

/// Two parts of one model keep their own mean colors: the second is not read
/// out of the first's.
#[test]
fn a_refused_draw_of_each_part_takes_its_own_color() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let two = model("models/two");
    r.upload_mesh(two, two_parts([1, 0]));
    for (part, entry) in [(0, 1), (1, 0)] {
        let f = frame(&mut r, |r| {
            run_out_of_light_sets(r, two);
            let p = params().only_submesh(part);
            r.draw_model_matrix(two, &Mat34::IDENTITY, Material::VertexLit, &p);
        });
        assert!(r.frame_times().light_refused > 0, "no set ran out");
        assert_eq!(r.frame_times().palette_means, 1, "part {part}");
        for (x, y, _) in inside() {
            let got = px(&f, SIZE.0, x, y);
            let want = COLORS[entry];
            assert!(near(&got[..3], &want), "part {part}: {got:?} for {want:?}");
        }
    }
}

/// Each light its own set, until none is left: `model` behind the draw that
/// comes after.
fn run_out_of_light_sets(r: &mut PcRenderer, model: ModelId) {
    for i in 0..600 {
        r.set_light(&Light {
            ambient: i as f32 / 600.0,
            ..Light::DEFAULT
        });
        let mut behind = Mat34::IDENTITY;
        behind.m[2][3] = 0.2;
        r.draw_model_matrix(
            model,
            &behind,
            Material::VertexLit,
            &params().only_submesh(0),
        );
    }
}

/// [`params`] under a texture with holes in its left half.
fn with_holes(r: &mut PcRenderer) -> ModelParams {
    let masked = trino_core::SpriteId(6001);
    let texels: Vec<u8> = (0..SIDE * SIDE)
        .flat_map(|i| [255, 255, 255, if i % SIDE < SIDE / 2 { 0 } else { 255 }])
        .collect();
    r.upload_sprite(masked, SIDE, SIDE, &texels);
    ModelParams {
        texture: Some(masked),
        ..params()
    }
}

/// [`mesh`] twice over, a part each: `entries[i]` is the whole of part `i`.
fn two_parts(entries: [u8; 2]) -> Vec<u8> {
    let mut out = b"TMDL".to_vec();
    out.extend_from_slice(&6u32.to_le_bytes());
    out.extend_from_slice(&6u32.to_le_bytes());
    for v in CORNERS.as_flattened().repeat(2) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for v in [0.0f32, 0.0, -1.0].repeat(6) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&[255; 24]);
    for i in 0..6u16 {
        out.extend_from_slice(&i.to_le_bytes());
    }
    out.extend_from_slice(b"TXUV");
    out.extend_from_slice(&48u32.to_le_bytes());
    for v in [0.0f32, 1.0, 0.5, 0.0, 1.0, 1.0].repeat(2) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(b"SURF");
    out.extend_from_slice(&32u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&id().0.to_le_bytes());
    for e in entries.into_iter().flat_map(|e| [e; 3]) {
        out.extend_from_slice(&[e, 0, 255, 0]);
    }
    out.extend_from_slice(b"SUBM");
    out.extend_from_slice(&76u32.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    for first in [0u32, 3] {
        for v in [first, 3, 0, u32::MAX, 1] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in [0.0f32, 0.0, 0.0, 2.0] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out
}

/// A mesh whose vertices were let go of can't be walked for its mean: the
/// draw keeps its own tint and asks for them back.
#[test]
fn a_refused_draw_of_a_released_mesh_asks_for_it() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    // (Only the GPU path lets a mesh go.)
    r.set_hw_tnl(true);
    r.set_memory_policy(MemoryPolicy {
        release_meshes: Some(1),
        ..MemoryPolicy::SAVE
    });
    let tri = model("models/released");
    let cover = model("models/cover");
    r.upload_mesh(tri, mesh([1, 1, 1]));
    r.upload_mesh(cover, mesh([0, 0, 0]));
    let draw = |r: &mut PcRenderer| {
        frame(r, |r| {
            r.draw_model_matrix(tri, &Mat34::IDENTITY, Material::VertexLit, &params());
        })
    };
    let whole = r.mesh_bytes(tri);
    for _ in 0..5 {
        draw(&mut r);
    }
    r.memory_asked();
    r.memory_is_fine();
    draw(&mut r);
    assert!(r.mesh_bytes(tri) < whole, "the mesh was not released");
    assert!(r.take_wanted_meshes().is_empty());
    frame(&mut r, |r| {
        run_out_of_light_sets(r, cover);
        r.draw_model_matrix(tri, &Mat34::IDENTITY, Material::VertexLit, &params());
    });
    assert!(r.frame_times().light_refused > 0, "no set ran out");
    assert_eq!(r.frame_times().palette_means, 1, "the cover's alone");
    assert!(r.take_wanted_meshes().contains(&tri));
}

/// Entry 0 as bricks: high faces of its color and low, dark mortar.
fn upload_bricks(r: &mut PcRenderer) {
    r.upload_palette(id(), &table(BRICKS))
        .expect("a whole table");
    let layers = array_layers(COLORS.len());
    let texels = |f: &dyn Fn(bool) -> [u8; 4]| -> Vec<u8> {
        (0..BRICKS * BRICKS)
            .flat_map(|i| f(brick(i % BRICKS, i / BRICKS)))
            .collect()
    };
    let [red, green, blue] = COLORS[0];
    let colors = texels(&|face| match face {
        true => [red, green, blue, 255],
        false => [40, 40, 40, 255],
    });
    let maps = texels(&|face| [128, 128, 255, if face { 255 } else { 0 }]);
    for (which, data) in [(PaletteArray::Color, colors), (PaletteArray::Maps, maps)] {
        let levels: Vec<[&[u8]; 1]> = (0..layers).map(|_| [data.as_slice()]).collect();
        let refs: Vec<&[&[u8]]> = levels.iter().map(|l| l.as_slice()).collect();
        assert!(r.upload_palette_layers(id(), which, None, &refs));
    }
}

/// The surface of a palette material with `parallax`.
fn marching(r: &mut PcRenderer, depth_mm: u16, flags: u8) -> LayersId {
    r.surface(&Surface {
        palette: Some(PaletteRef {
            id: id(),
            tints: [Color::WHITE; 4],
        }),
        parallax: Some(Parallax {
            depth_mm,
            steps: 48,
            fade_dm: [120, 180],
            flags,
        }),
        ..Surface::NONE
    })
}

fn at_a_slant() -> Camera3 {
    Camera3 {
        eye: Vec3::new(1.6, 0.3, -1.7),
        ..camera()
    }
}

/// A palette material's `parallax` marches the palette's own heights: the
/// bricks are read past the mortar's depth, on both T&L paths, the views say
/// what the march did, and the level `Off` draws them flat.
#[test]
fn a_palette_marches_by_its_surfaces_parallax() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    upload_bricks(&mut r);
    let tri = model("models/marched");
    r.upload_mesh(tri, mesh([0, 0, 0]));
    let flat = ModelParams {
        double_sided: true,
        ..ModelParams::DEFAULT
    };
    let deep = ModelParams {
        layers: marching(&mut r, 200, 0),
        ..flat
    };
    let camera = at_a_slant();
    let inside = inside_of(&camera);
    let view = |r: &mut PcRenderer, view: DebugView, p: &ModelParams| {
        assert!(r.set_debug_view(view));
        r.begin_frame(Color::BLACK);
        r.set_camera(&camera);
        r.draw_model_matrix(tri, &Mat34::IDENTITY, Material::VertexLit, p);
        r.end_frame();
        let values = r.read_view_values().expect("a view's values");
        let of = |&(x, y, _): &(u32, u32, [f32; 3])| values[(y * SIZE.0 + x) as usize];
        inside.iter().map(of).collect::<Vec<[f32; 4]>>()
    };
    let moved = |a: &[[f32; 4]], b: &[[f32; 4]]| {
        let far = |(a, b): &(&[f32; 4], &[f32; 4])| (a[0] - b[0]).abs() > 0.1;
        a.iter().zip(b).filter(far).count()
    };
    let mean = |v: &[[f32; 4]], k: usize| v.iter().map(|v| v[k]).sum::<f32>() / v.len() as f32;
    let depth = |v: &[[f32; 4]]| {
        let meters = |v: &[f32; 4]| v[0] + v[1] + v[2] / 1024.0;
        v.iter().map(meters).sum::<f32>() / v.len() as f32
    };
    let mut paths = Vec::new();
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let straight = view(&mut r, DebugView::Base, &flat);
        let marched = view(&mut r, DebugView::Base, &deep);
        let shifted = moved(&straight, &marched);
        assert!(
            shifted > inside.len() / 20,
            "hardware {hw}: {shifted} of {} moved",
            inside.len()
        );
        paths.push(marched);
        assert_eq!(mean(&view(&mut r, DebugView::Steps, &flat), 0), 0.0);
        let steps = mean(&view(&mut r, DebugView::Steps, &deep), 0);
        assert!(steps > 2.0, "hardware {hw}: {steps} steps");
        let near_face = depth(&view(&mut r, DebugView::Depth, &flat));
        let behind = depth(&view(&mut r, DebugView::Depth, &deep));
        assert!(
            near_face > 1.0,
            "hardware {hw}: the view's depth {near_face}"
        );
        assert!(behind > near_face + 0.005, "{behind} past {near_face}");
        // The density is the heaviest layer's: its texels over the meters.
        let density = view(&mut r, DebugView::Density, &deep);
        assert!(density.iter().all(|v| v[1] == 1.0), "textured");
        let texels = density
            .iter()
            .map(|v| density_of([v[0], v[1], v[2]]).unwrap());
        let texels = texels.sum::<f32>() / density.len() as f32;
        assert!(texels > 5.0 && texels < 50.0, "{texels} texels a meter");
    }
    let apart = moved(&paths[0], &paths[1]);
    assert!(apart < inside.len() / 100, "the paths differ in {apart}");
    assert!(r.set_debug_view(DebugView::Off));
    r.apply_quality(&QualitySettings {
        surface: SurfaceSetting::Off,
        msaa: 1,
        ..QualitySettings::HIGH
    });
    let off = view(&mut r, DebugView::Base, &deep);
    let straight = view(&mut r, DebugView::Base, &flat);
    assert_eq!(moved(&off, &straight), 0, "no march at the level Off");
}

/// A palette model with `relief_edges` (`RLFW`): the strip's triangles are
/// the relief, so the parallax leaves them alone, and the others march, on
/// both T&L paths and the same on both.
#[test]
fn a_palettes_parallax_leaves_the_relief_strip_alone() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    upload_bricks(&mut r);
    let camera = at_a_slant();
    let flat = ModelParams {
        double_sided: true,
        ..ModelParams::DEFAULT
    };
    let deep = ModelParams {
        layers: marching(&mut r, 200, 0),
        ..flat
    };
    // The triangle as `relief_edges` writes it, with what each corner leaves
    // the march.
    let weighed = |weights: [u8; 3]| {
        let mut out = mesh([0, 0, 0]);
        out.extend_from_slice(b"RLFW");
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&weights);
        out.push(0);
        out
    };
    let strip = model("models/on-the-strip");
    r.upload_mesh(strip, weighed([0, 0, 255]));
    let face = model("models/off-the-strip");
    r.upload_mesh(face, weighed([0, 255, 255]));
    let shoot = |r: &mut PcRenderer, id: ModelId, p: &ModelParams| {
        frame(r, |r| {
            r.set_camera(&camera);
            r.draw_model_matrix(id, &Mat34::IDENTITY, Material::VertexLit, p);
        })
    };
    let far = |a: &[u8], b: &[u8]| {
        let pairs = a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0);
        pairs.filter(|(a, b)| !near(*a, *b)).count()
    };
    let mut paths = Vec::new();
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let still = shoot(&mut r, strip, &flat);
        let on_strip = shoot(&mut r, strip, &deep);
        assert_eq!(r.stats().tnl.pc_gpu_draws > 0, hw);
        let off_strip = shoot(&mut r, face, &deep);
        let moved = far(&still, &off_strip);
        assert!(moved > 300, "hardware {hw}: the face marches ({moved})");
        let left = far(&still, &on_strip);
        assert!(left < 30, "hardware {hw}: the strip marched ({left})");
        paths.push([on_strip, off_strip]);
    }
    for (what, k) in [("strip", 0), ("face", 1)] {
        let apart = far(&paths[0][k], &paths[1][k]);
        assert!(apart < 300, "{what}: the paths differ in {apart}");
    }
}

/// `write_depth` on a palette material: a plane behind the face, nearer than
/// the mortar, shows in the joints.
#[test]
fn a_marched_palette_writes_the_depth_it_shows() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    upload_bricks(&mut r);
    let tri = model("models/written");
    r.upload_mesh(tri, mesh([0, 0, 0]));
    let plane = model("models/behind");
    let mut bare = mesh([0, 0, 0]);
    bare.truncate(bare.len() - 28);
    r.upload_mesh(plane, bare);
    let mut back = Mat34::IDENTITY;
    back.m[2][3] = 0.06;
    let green = ModelParams {
        tint: Color::rgb(0, 255, 0),
        ..params()
    };
    let camera = at_a_slant();
    for (flags, hw) in [
        (0, true),
        (0, false),
        (Parallax::WRITE_DEPTH, true),
        (Parallax::WRITE_DEPTH, false),
    ] {
        r.set_hw_tnl(hw);
        let p = ModelParams {
            layers: marching(&mut r, 200, flags),
            double_sided: true,
            ..ModelParams::DEFAULT
        };
        r.begin_frame(Color::BLACK);
        r.set_camera(&camera);
        r.draw_model_matrix(plane, &back, Material::VertexLit, &green);
        r.draw_model_matrix(tri, &Mat34::IDENTITY, Material::VertexLit, &p);
        r.end_frame();
        let f = r.read_offscreen();
        let through = inside_of(&camera)
            .iter()
            .filter(|&&(x, y, _)| {
                let got = px(&f, SIZE.0, x, y);
                got[1] > 200 && got[0] < 40
            })
            .count();
        match flags {
            0 => assert_eq!(through, 0, "hardware {hw}: the face covers it"),
            _ => assert!(through > 200, "hardware {hw}: {through} pixels through"),
        }
    }
}

/// A warm-up asked before the first palette builds its pipelines for what
/// frames draw with; asked with one loaded, for all it names.
#[test]
fn a_warm_up_from_before_the_palette_builds_what_frames_draw() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    r.set_internal_size(SIZE.0, SIZE.1);
    let total = |r: &PcRenderer| {
        let c = r.pipeline_counts();
        c.render_thread + c.precompiled
    };
    r.precompile(&PrecompileRequest::EVERYTHING.blocking());
    r.note_data_map();
    frame(&mut r, |_| {});
    let before = total(&r);
    upload(&mut r);
    let late = total(&r) - before;
    r.precompile(&PrecompileRequest::EVERYTHING.blocking());
    let all = total(&r) - before;
    eprintln!("a palette after its warm-up: {late} pipelines of {all}");
    assert!(late > 0 && late < all, "{late} of {all}");
}

/// A level that loads under frames of 2D alone (a loading screen, a story's
/// panel) is warmed for the light its request names, not for what the panel
/// draws with: its first frame builds nothing.
#[test]
fn a_level_loaded_under_2d_frames_is_warmed_for_its_own_light() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    r.set_internal_size(SIZE.0, SIZE.1);
    let light = LinearLight::DEFAULT;
    let post = PostSettings::default();
    r.precompile(&PrecompileRequest::EVERYTHING.blocking());
    let panel = |r: &mut PcRenderer| {
        frame(r, |r| {
            r.fill_rect(Rect::new(0.0, 0.0, 40.0, 20.0), Color::WHITE)
        });
    };
    panel(&mut r);
    let level = PrecompileRequest::EVERYTHING
        .with_surfaces()
        .with_linear(LinearPasses::of(&light));
    r.precompile(&level);
    panel(&mut r);
    // Its group arrives: a palette, then a surface that marches.
    upload_bricks(&mut r);
    let layers = marching(&mut r, 200, 0);
    let t0 = std::time::Instant::now();
    while !r.precompile_status().is_done() {
        assert!(t0.elapsed().as_secs() < 300, "{:?}", r.precompile_status());
        panel(&mut r);
    }
    let mesh_id = model("models/level");
    r.upload_mesh(mesh_id, mesh([0, 1, 2]));
    let before = r.pipeline_counts().render_thread;
    let flat = ModelParams {
        shading: Shading::Gouraud,
        ..params()
    };
    let marched = ModelParams { layers, ..flat };
    frame(&mut r, |r| {
        r.set_linear_light(Some(&light));
        r.set_post(Some(&post));
        for p in [marched, flat] {
            r.draw_model_matrix(mesh_id, &Mat34::IDENTITY, Material::VertexLit, &p);
        }
    });
    assert_eq!(
        r.pipeline_counts().render_thread - before,
        0,
        "the level's first frame built pipelines"
    );
}

/// A warm-up from before the first ground builds what frames draw with, as
/// one from before the first palette does; asked again, all of it.
#[test]
fn a_warm_up_from_before_the_first_ground_builds_what_frames_draw() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    r.set_internal_size(SIZE.0, SIZE.1);
    let total = |r: &PcRenderer| {
        let c = r.pipeline_counts();
        c.render_thread + c.precompiled
    };
    r.precompile(&PrecompileRequest::EVERYTHING.blocking());
    frame(&mut r, |_| {});
    let before = total(&r);
    let slot = trino_core::SurfaceLayer::new(
        trino_core::SpriteId(8001),
        1.0,
        trino_core::LayerBlend::Multiply,
    );
    let soot = trino_core::SurfaceLayers::new(trino_core::SpriteId(8002), 1.0).with(0, slot);
    r.surface(&Surface::NONE.with_layers(soot.with(3, slot)));
    let t0 = std::time::Instant::now();
    while !r.precompile_status().is_done() {
        assert!(t0.elapsed().as_secs() < 300, "{:?}", r.precompile_status());
        frame(&mut r, |_| {});
    }
    let late = total(&r) - before;
    r.precompile(&PrecompileRequest::EVERYTHING.blocking());
    let all = total(&r) - before;
    eprintln!("a ground after its warm-up: {late} pipelines of {all}");
    assert!(late > 0 && late < all, "{late} of {all}");
}

/// A warm-up from before the first mark over a marched wall builds what
/// frames draw with, as one from before the first ground does.
#[test]
fn a_warm_up_from_before_the_first_marched_mark_builds_what_frames_draw() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    r.set_internal_size(SIZE.0, SIZE.1);
    let total = |r: &PcRenderer| {
        let c = r.pipeline_counts();
        c.render_thread + c.precompiled
    };
    r.precompile(&PrecompileRequest::EVERYTHING.blocking());
    frame(&mut r, |_| {});
    let before = total(&r);
    let mut marked = Surface::NONE;
    marked.maps.height = trino_core::SpriteId(8003);
    marked.parallax = Some(trino_core::Parallax {
        depth_mm: 40,
        steps: 16,
        fade_dm: [120, 180],
        flags: trino_core::Parallax::UNDER,
    });
    r.surface(&marked);
    let t0 = std::time::Instant::now();
    while !r.precompile_status().is_done() {
        assert!(t0.elapsed().as_secs() < 300, "{:?}", r.precompile_status());
        frame(&mut r, |_| {});
    }
    let late = total(&r) - before;
    r.precompile(&PrecompileRequest::EVERYTHING.blocking());
    let all = total(&r) - before;
    eprintln!("a marched mark after its warm-up: {late} pipelines of {all}");
    assert!(late > 0 && late < all, "{late} of {all}");
}

/// A palette draw with no light set left draws its own texture, and is cut by
/// it, alone or as a copy.
#[test]
fn a_refused_palette_draw_keeps_its_textures_holes() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    r.set_hw_tnl(true);
    let [tri, two] = ["models/tri", "models/two"].map(model);
    r.upload_mesh(tri, mesh([2, 2, 2]));
    r.upload_mesh(two, two_parts([1, 0]));
    let skin = with_holes(&mut r);
    for instanced in [false, true] {
        let f = frame(&mut r, |r| {
            run_out_of_light_sets(r, two);
            if instanced {
                let one = [Instance::new(Mat34::IDENTITY)];
                r.draw_model_instances_with(tri, &one, &[], &skin);
            } else {
                r.draw_model_matrix(tri, &Mat34::IDENTITY, Material::VertexLit, &skin);
            }
        });
        assert!(r.frame_times().light_refused > 0, "no set ran out");
        // (What stands behind it is at the same pixels: the holes show the
        // parts drawn to run out of sets, of another color.)
        let mut counts = [0, 0];
        for (x, y, _) in inside() {
            let got = px(&f, SIZE.0, x, y);
            counts[usize::from(near(&got[..3], &COLORS[2]))] += 1;
        }
        let [holes, solid] = counts;
        assert!(holes > 0 && solid > 0, "instanced {instanced}: {counts:?}");
    }
}

/// A copy refused by both the linear light's sets and the base light's takes
/// nothing back from the count of draws lit without a linear light.
#[test]
fn a_copy_refused_under_a_linear_light_counts_nothing_back() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    r.set_hw_tnl(true);
    let [tri, two] = ["models/tri", "models/two"].map(model);
    r.upload_mesh(tri, mesh([2, 2, 2]));
    r.upload_mesh(two, two_parts([1, 0]));
    let lit = ModelParams {
        shading: Shading::Gouraud,
        ..with_holes(&mut r)
    };
    frame(&mut r, |r| {
        run_out_of_light_sets(r, two);
        r.set_linear_light(Some(&LinearLight::DEFAULT));
        for i in 0..600 {
            r.set_light(&Light {
                ambient: i as f32 / 600.0,
                ..Light::DEFAULT
            });
            let mut behind = Mat34::IDENTITY;
            behind.m[2][3] = 0.2;
            let part = ModelParams {
                shading: Shading::Gouraud,
                ..params().only_submesh(0)
            };
            r.draw_model_matrix(two, &behind, Material::VertexLit, &part);
        }
        let one = [Instance::new(Mat34::IDENTITY)];
        r.draw_model_instances_with(tri, &one, &[], &lit);
    });
    assert!(r.frame_times().light_refused > 0, "no set ran out");
    assert_eq!(r.frame_times().linear_mixed, 0);
}

/// A palette draw shades over a white texel, so its own texture's holes are
/// in neither the picture nor the shadow.
#[test]
fn a_palette_draws_shadow_has_no_holes_its_picture_lacks() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let tri = model("models/tri");
    r.upload_mesh(tri, mesh([1, 1, 1]));
    let wall = model("models/wall");
    let slab = Primitive {
        shape: Shape::Box {
            size: [6.0, 6.0, 0.1],
        },
        color: [220, 220, 220, 255],
        pivot: Pivot::Center,
        ..Primitive::default()
    };
    r.upload_mesh(wall, slab.build().encode().unwrap());
    let holed = ModelParams {
        shading: Shading::Gouraud,
        shadow: ShadowCast::Mesh,
        ..with_holes(&mut r)
    };
    let mut draw = |cast: ModelParams| {
        frame(&mut r, |r| {
            r.set_light(&Light {
                dir: Vec3::new(0.35, -0.35, 0.87),
                ..Light::DEFAULT
            });
            r.set_shadows(Some(&ShadowSettings::DEFAULT));
            r.set_alpha_cutoff(Some(0.5));
            let mut behind = Mat34::IDENTITY;
            behind.m[2][3] = 0.4;
            r.draw_model_matrix(wall, &behind, Material::VertexLit, &ModelParams::DEFAULT);
            r.draw_model_matrix(tri, &Mat34::IDENTITY, Material::VertexLit, &cast);
        })
    };
    let plain = ModelParams {
        texture: None,
        ..holed
    };
    let whole = draw(plain);
    let unshadowed = draw(ModelParams {
        shadow: ShadowCast::None,
        ..plain
    });
    assert!(whole != unshadowed, "no shadow to tell by");
    assert!(draw(holed) == whole, "the shadow has the texture's holes");
}

/// What to warm, one renderer each, and whether under MSAA. A whole warm-up
/// holds thousands of pipelines at once. A virtual Mac's GPU (CI's) refuses
/// the next one somewhere past 1,000 of these, and a software driver (CI's on
/// Linux and Windows) keeps megabytes of each, which ended a 16 GB machine. So
/// there it goes in parts: a frame's settings, without the post stack's twins.
fn whole_warm_up(adapter: &str) -> Vec<(PrecompileRequest, bool)> {
    let passes = trino_core::LinearPasses {
        reflection: true,
        measured: true,
        sky_table: true,
        lamp_shadows: true,
    };
    let blend = trino_core::lit::LinearBlend::ALL;
    let all = PrecompileRequest::EVERYTHING.with_surfaces().blocking();
    let current = PrecompileRequest::CURRENT.with_surfaces().blocking();
    if ["Paravirtual", "llvmpipe", "Basic Render"]
        .iter()
        .any(|a| adapter.contains(a))
    {
        vec![
            (current.with_linear(passes), true),
            (current.with_linear_blend(blend), true),
            (current.with_linear(passes).with_linear_blend(blend), false),
        ]
    } else {
        vec![(all.with_linear(passes).with_linear_blend(blend), false)]
    }
}

/// Every pipeline of the surface family a warm-up can name, for maps and
/// palettes, with and without written depth: each builds (a shader that does
/// not compile, or a layout that does not match it, panics), and a frame of
/// each kind under a linear light draws. The counts are the report's.
#[test]
fn every_surface_and_palette_variant_builds() {
    let _gpu = gpu();
    let Some(adapter) = headless(SimProfile::Native).map(|r| r.adapter_info()) else {
        return;
    };
    let mut counts = Vec::new();
    for (kind, palette, ground, depth) in [
        ("maps", false, false, false),
        ("maps and parallax", false, false, true),
        ("ground", false, true, false),
        ("ground and parallax", false, true, true),
        ("palette", true, false, false),
        ("palette and parallax", true, false, true),
    ] {
        let mut count = 0;
        for (request, msaa) in whole_warm_up(&adapter) {
            let Some(mut r) = headless(SimProfile::Native) else {
                return;
            };
            r.set_internal_size(SIZE.0, SIZE.1);
            r.note_data_map();
            r.set_msaa(msaa);
            if palette {
                upload(&mut r);
            }
            let p = Parallax {
                depth_mm: 100,
                steps: 32,
                fade_dm: [120, 180],
                flags: Parallax::WRITE_DEPTH,
            };
            let slot = trino_core::SurfaceLayer::new(
                trino_core::SpriteId(8001),
                1.0,
                trino_core::LayerBlend::Multiply,
            );
            let soot =
                trino_core::SurfaceLayers::new(trino_core::SpriteId(8002), 1.0).with(0, slot);
            let height = trino_core::SpriteId(8000);
            let maps = trino_core::SurfaceMaps::NONE.with_height(height, 0);
            let layers = match (palette, ground) {
                (true, _) if depth => marching(&mut r, 100, Parallax::WRITE_DEPTH),
                (true, _) => LayersId::NONE,
                (false, false) if !depth => LayersId::NONE,
                (false, false) => {
                    r.upload_sprite(height, SIDE, SIDE, &[128; (SIDE * SIDE * 4) as usize]);
                    r.surface(&Surface {
                        parallax: Some(p),
                        ..Surface::of(maps)
                    })
                }
                // A fourth slot, or (a parallax marches the slots by the UVs
                // alone) three that the waterline wets.
                (false, true) if !depth => {
                    r.surface(&Surface::NONE.with_layers(soot.with(3, slot)))
                }
                (false, true) => r.surface(&Surface {
                    parallax: Some(p),
                    ..Surface::NONE.with_layers(soot.wetting().with_relief(25))
                }),
            };
            r.precompile(&request);
            let c = r.pipeline_counts();
            eprintln!("{kind}: {} + {}", c.render_thread, c.precompiled);
            count += c.render_thread + c.precompiled;
            let tri = model("models/every");
            r.upload_mesh(tri, mesh([0, 1, 2]));
            let p = ModelParams {
                layers,
                double_sided: true,
                ..ModelParams::DEFAULT
            };
            for hw in [true, false] {
                r.set_hw_tnl(hw);
                for light in [None, Some(LinearLight::DEFAULT)] {
                    frame(&mut r, |r| {
                        r.set_linear_light(light.as_ref());
                        r.draw_model_matrix(tri, &Mat34::IDENTITY, Material::VertexLit, &p);
                    });
                }
                for view in [DebugView::Depth, DebugView::Density] {
                    assert!(r.set_debug_view(view));
                    frame(&mut r, |r| {
                        r.draw_model_matrix(tri, &Mat34::IDENTITY, Material::VertexLit, &p);
                    });
                }
                assert!(r.set_debug_view(DebugView::Off));
            }
        }
        counts.push((kind, count));
    }
    eprintln!("pipelines after a whole warm-up: {counts:?}");
    let count = |i: usize| counts[i].1;
    for (without, with) in [(0, 1), (0, 2), (2, 3), (0, 4), (4, 5)] {
        assert!(count(with) > count(without), "{counts:?}");
    }
}

/// A palette's march past its fade takes the palette's pipeline without one
/// and draws the same bytes (`march_past`, ADR 0122), on the GPU path.
#[test]
fn a_palette_past_the_fade_draws_the_same_without_its_march() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    // (Only the GPU path cuts a march.)
    r.set_hw_tnl(true);
    upload_bricks(&mut r);
    let tri = model("models/marched-far");
    // (With its sphere, which a mesh without one is never past.)
    let mut blob = mesh([0, 0, 0]);
    blob.extend_from_slice(b"BNDS");
    blob.extend_from_slice(&16u32.to_le_bytes());
    for v in [0.05f32, 0.05, 0.0, 1.5] {
        blob.extend_from_slice(&v.to_le_bytes());
    }
    r.upload_mesh(tri, blob);
    // The march ends 0.5 m from the eye: the triangle is all past it.
    let layers = r.surface(&Surface {
        palette: Some(PaletteRef {
            id: id(),
            tints: [Color::WHITE; 4],
        }),
        parallax: Some(Parallax {
            depth_mm: 200,
            steps: 48,
            fade_dm: [1, 5],
            flags: 0,
        }),
        ..Surface::NONE
    });
    let params = ModelParams {
        double_sided: true,
        layers,
        ..ModelParams::DEFAULT
    };
    let mut frames = Vec::new();
    for cut in [false, true] {
        r.set_march_cut(cut);
        r.begin_frame(Color::BLACK);
        r.set_camera(&at_a_slant());
        r.draw_model_matrix(tri, &Mat34::IDENTITY, Material::VertexLit, &params);
        r.end_frame();
        assert_eq!(r.marches_cut(), cut as u32);
        frames.push(r.read_offscreen());
    }
    assert!(frames[0] == frames[1], "the cut moved pixels");
}
