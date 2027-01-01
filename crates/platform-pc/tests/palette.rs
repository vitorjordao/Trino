//! Surface palettes on the PC renderer (issue #367, ADR 0123): every pixel of
//! a triangle is what `trino_core::palette` says, on both T&L paths; ten
//! tinted copies are one draw; a 33rd set of tints is counted; the console
//! profiles draw the vertex colors. GPU-gated like the goldens.

mod common;
#[path = "common/surface_ref.rs"]
mod surface_ref;

use common::{headless, model, px};
use trino_core::lit::LinearLight;
use trino_core::palette::{
    ENTRY_USED, PaletteId, PalettePoint, PaletteTexel, SurfacePalette, array_layers,
};
use trino_core::render3d::Camera3;
use trino_core::{
    BillboardParams, Color, DebugView, Instance, Light, LodFade, Mat34, Material, ModelId,
    ModelParams, PrecompileRequest, Renderer, Shading, Vec2, Vec3,
};
use trino_platform_pc::{PaletteArray, PcRenderer, SimProfile};

const SIZE: (u32, u32) = (240, 160);
const SIDE: u32 = 4;
const PALETTE: &str = "surfaces/test";
const BLEND: f32 = 0.25;

/// The colors of the three surfaces; the second takes tint slot 1.
const COLORS: [[u8; 3]; 3] = [[220, 60, 40], [200, 200, 200], [30, 90, 210]];

fn id() -> PaletteId {
    PaletteId::from_name(PALETTE)
}

/// A `TPAL` of the three surfaces, `side` texels a layer: no dirt, no
/// variation.
fn table(side: u32) -> Vec<u8> {
    table_of(&COLORS, side)
}

/// As [`table`], with a surface of each color.
fn table_of(colors: &[[u8; 3]], side: u32) -> Vec<u8> {
    let n = colors.len();
    let layers = array_layers(n);
    let mut out = b"TPAL".to_vec();
    out.extend_from_slice(&[1, n as u8, layers as u8, 0]);
    out.extend_from_slice(&(side as u16).to_le_bytes());
    out.extend_from_slice(&(side as u16).to_le_bytes());
    for v in [2.0f32, BLEND, 1.0, 6.0, 0.0, 0.0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&[255; 16]);
    for (i, c) in colors.iter().enumerate() {
        out.extend_from_slice(c);
        out.push(u8::from(i == 1));
        out.extend_from_slice(&1.0f32.to_le_bytes());
        out.extend_from_slice(&1.0f32.to_le_bytes());
        out.extend_from_slice(&[ENTRY_USED, i as u8, 0, 0]);
    }
    for array in [1000u32, 2000] {
        for i in 0..layers {
            out.extend_from_slice(&(array + i.min(n - 1) as u32).to_le_bytes());
        }
    }
    out
}

/// Flat normal, fully rough, half high.
const MAPS: [u8; 4] = [128, 128, 255, 128];

fn upload(r: &mut PcRenderer) {
    upload_of(r, &COLORS);
}

fn upload_of(r: &mut PcRenderer, surfaces: &[[u8; 3]]) {
    r.upload_palette(id(), &table_of(surfaces, SIDE))
        .expect("a whole table");
    let layers = array_layers(surfaces.len());
    let solid = |c: [u8; 4]| c.repeat((SIDE * SIDE) as usize);
    let colors: Vec<_> = (0..layers)
        .map(|i| {
            let [r, g, b] = surfaces[i.min(surfaces.len() - 1)];
            solid([r, g, b, 255])
        })
        .collect();
    let maps = vec![solid(MAPS); layers];
    for (which, data) in [(PaletteArray::Color, colors), (PaletteArray::Maps, maps)] {
        let levels: Vec<[&[u8]; 1]> = data.iter().map(|l| [l.as_slice()]).collect();
        let refs: Vec<&[&[u8]]> = levels.iter().map(|l| l.as_slice()).collect();
        assert!(r.upload_palette_layers(id(), which, None, &refs));
    }
}

/// A triangle facing the camera of [`camera`], its corners.
const CORNERS: [[f32; 3]; 3] = [[-1.1, -0.9, 0.0], [0.0, 1.0, 0.0], [1.2, -0.8, 0.0]];

/// A TMDL of the triangle with UVs and a `SURF` of `entries`.
fn mesh(entries: [u8; 3]) -> Vec<u8> {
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
    for v in [0.0f32, 1.0, 0.5, 0.0, 1.0, 1.0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(b"SURF");
    out.extend_from_slice(&20u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&id().0.to_le_bytes());
    for e in entries {
        out.extend_from_slice(&[e, 0, 255, 0]);
    }
    out
}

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
    let screen = Vec2::new(SIZE.0 as f32, SIZE.1 as f32);
    let [a, b, c] = CORNERS.map(|p| {
        let p = Vec3::new(p[0], p[1], p[2]);
        camera().world_to_screen(p, screen).expect("in front")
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
    for (hw, linear) in [(false, false), (true, false), (false, true), (true, true)] {
        r.set_hw_tnl(hw);
        let light = linear.then_some(LinearLight::DEFAULT);
        for to in ["a palette", "no palette", "an impostor"] {
            for instanced in [false, true] {
                // The palette draw is the level that goes, `to` the one that
                // comes; `None` is no change, each level alone.
                let mut shot = |go: Option<LodFade>, come: Option<LodFade>| {
                    frame(&mut r, |r| {
                        r.set_linear_light(light.as_ref());
                        let put = |r: &mut PcRenderer, id: ModelId| {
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
                             amount {amount} at ({x}, {y}): {got:?} for {want:?}"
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
    golden(&frames[1], "palette_border");
}

/// Compare with `tests/golden/pc/<name>.png` (or bless it).
fn golden(frame: &[u8], name: &str) {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../tests/golden/pc/{name}.png"));
    if std::env::var("TRINO_BLESS").is_ok() && !path.exists() {
        common::write_png(&path, SIZE.0, SIZE.1, frame);
    }
    let file = std::fs::File::open(&path).expect("the golden (TRINO_BLESS=1 writes it)");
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
