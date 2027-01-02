//! Painted instances of a palette model (issue #372, ADR 0128): the mask's
//! surfaces reach the palette on both T&L paths, and an instance without one
//! draws the model's frame. GPU-gated like the goldens.

mod common;
#[path = "common/surface_ref.rs"]
mod surface_ref;

use common::{headless, model, px};
use trino_asset_pipeline::paint::{mask_blob, push_mask};
use trino_core::lit::LinearLight;
use trino_core::math3d::Quat;
use trino_core::paint::{own_section, wet_scale};
use trino_core::palette::{
    ENTRY_USED, PaletteId, PalettePoint, PaletteTexel, SurfacePalette, array_layers,
};
use trino_core::render3d::Camera3;
use trino_core::{
    Color, Mat34, Material, ModelId, ModelParams, Renderer, Shading, SpriteId, Vec2, Vec3,
};
use trino_platform_pc::{PaletteArray, PcRenderer, SimProfile};

const SIZE: (u32, u32) = (240, 160);
const SIDE: u32 = 4;
const COLORS: [[u8; 3]; 3] = [[220, 60, 40], [200, 200, 200], [30, 90, 210]];
const DIRT_SPRITE: SpriteId = SpriteId(6100);
const DIRT_COLOR: [u8; 4] = [40, 200, 60, 255];
/// Flat normal, fully rough, half high.
const MAPS: [u8; 4] = [128, 128, 255, 128];
const CORNERS: [[f32; 3]; 3] = [[-1.1, -0.9, 0.0], [0.0, 1.0, 0.0], [1.2, -0.8, 0.0]];
/// The model's own surfaces: one entry, half occluded (which a mask that
/// says the same must not darken a second time).
const OWN: [[u8; 4]; 3] = [[0, 0, 128, 0]; 3];
const MASK: u32 = 7;

fn id() -> PaletteId {
    PaletteId::from_name("surfaces/test")
}

/// A `TPAL` of the three surfaces with one dirt picture.
fn table() -> Vec<u8> {
    let n = COLORS.len();
    let layers = array_layers(n);
    let mut out = b"TPAL".to_vec();
    out.extend_from_slice(&[1, n as u8, layers as u8, 0]);
    out.extend_from_slice(&(SIDE as u16).to_le_bytes());
    out.extend_from_slice(&(SIDE as u16).to_le_bytes());
    for v in [2.0f32, 0.25, 1.0, 6.0, 0.0, 0.0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&DIRT_SPRITE.0.to_le_bytes());
    out.extend_from_slice(&[255; 16]);
    for (i, c) in COLORS.iter().enumerate() {
        out.extend_from_slice(c);
        out.push(0);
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

/// A triangle with UVs, and a `SURF` of [`OWN`] when `palette`.
fn mesh(palette: bool) -> Vec<u8> {
    mesh_of(palette.then_some(OWN))
}

/// The same with `surf` for its `SURF`, if any.
fn mesh_of(surf: Option<[[u8; 4]; 3]>) -> Vec<u8> {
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
    if let Some(surf) = surf {
        out.extend_from_slice(b"SURF");
        out.extend_from_slice(&20u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&id().0.to_le_bytes());
        out.extend(surf.as_flattened());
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

/// A native renderer with the palette, its dirt, and the two triangles:
/// `models/walled` with the palette's surfaces, `models/bare` without.
fn renderer() -> Option<(PcRenderer, ModelId, ModelId)> {
    let mut r = headless(SimProfile::Native)?;
    r.set_internal_size(SIZE.0, SIZE.1);
    let solid = |c: [u8; 4]| c.repeat((SIDE * SIDE) as usize);
    r.upload_sprite(DIRT_SPRITE, SIDE, SIDE, &solid(DIRT_COLOR));
    r.upload_palette(id(), &table()).expect("a whole table");
    let layers = array_layers(COLORS.len());
    let colors: Vec<_> = (0..layers)
        .map(|i| {
            let [r, g, b] = COLORS[i.min(COLORS.len() - 1)];
            solid([r, g, b, 255])
        })
        .collect();
    let maps = vec![solid(MAPS); layers];
    for (which, data) in [(PaletteArray::Color, colors), (PaletteArray::Maps, maps)] {
        let levels: Vec<[&[u8]; 1]> = data.iter().map(|l| [l.as_slice()]).collect();
        let refs: Vec<&[&[u8]]> = levels.iter().map(|l| l.as_slice()).collect();
        assert!(r.upload_palette_layers(id(), which, None, &refs));
    }
    let (walled, bare) = (model("models/walled"), model("models/bare"));
    r.upload_mesh(walled, mesh(true));
    r.upload_mesh(bare, mesh(false));
    Some((r, walled, bare))
}

fn frame(r: &mut PcRenderer, id: ModelId, mask: Option<u32>) -> Vec<u8> {
    r.begin_frame(Color::BLACK);
    r.set_camera(&camera());
    r.set_draw_mask(mask);
    r.draw_model_matrix(id, &Mat34::IDENTITY, Material::VertexLit, &params());
    r.set_draw_mask(None);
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

/// What the core's reference says of a pixel of `surf`, whose corners share
/// one dirt, occlusion and wet.
fn expected(surf: [[u8; 4]; 3], bary: [f32; 3]) -> [u8; 3] {
    let bytes = table();
    let palette = SurfacePalette::parse(&bytes).expect("a whole table");
    let [_, dirt, occlusion, wet] = surf[0];
    let at = PalettePoint {
        entries: surf.map(|s| s[0]),
        bary,
        uv: [0.0; 2],
        world: [0.0; 3],
        normal: [0.0, 0.0, -1.0],
        dirt: f32::from(dirt) / 255.0,
        occlusion: f32::from(occlusion) / 255.0,
    };
    let unit = |c: [u8; 4]| c.map(|v| f32::from(v) / 255.0);
    let sample = |e: u8, _| {
        let [r, g, b] = COLORS[e as usize];
        PaletteTexel {
            color: unit([r, g, b, 255])[..3].try_into().expect("three"),
            maps: unit(MAPS),
        }
    };
    let shade = palette.shade(&at, [Color::WHITE; 4], sample, |_| unit(DIRT_COLOR));
    // The palette's occlusion darkens the shading's ambient, which an unlit
    // draw has none of; wet darkens the vertex color.
    let wet = f32::from(wet_scale(0, wet)) / 255.0;
    shade
        .color
        .map(|v| (v.clamp(0.0, 1.0) * wet * 255.0 + 0.5) as u8)
}

fn worst(frame: &[u8], surf: [[u8; 4]; 3]) -> u8 {
    (inside().into_iter())
        .map(|(x, y, w)| {
            let got = px(frame, SIZE.0, x, y);
            let want = expected(surf, w);
            (0..3).map(|k| got[k].abs_diff(want[k])).max().unwrap_or(0)
        })
        .max()
        .unwrap_or(0)
}

#[test]
fn a_painted_instance_changes_what_the_palette_draws_on_both_paths() {
    let _gpu = gpu();
    let Some((mut r, walled, _)) = renderer() else {
        return;
    };
    let cases: [(&str, [[u8; 4]; 3]); 4] = [
        ("another entry", [[2, 0, 255, 0]; 3]),
        (
            "an entry a corner",
            [[2, 0, 255, 0], [1, 0, 255, 0], [0, 0, 255, 0]],
        ),
        ("dirt", [[0, 255, 255, 0]; 3]),
        ("wet", [[0, 0, 255, 255]; 3]),
    ];
    let bare: Vec<Vec<u8>> = [true, false]
        .into_iter()
        .map(|hw| {
            r.set_hw_tnl(hw);
            frame(&mut r, walled, None)
        })
        .collect();
    for (what, surf) in cases {
        assert!(r.upload_mask(MASK, &mask_blob(walled, &surf)));
        for (hw, bare) in [true, false].into_iter().zip(&bare) {
            r.set_hw_tnl(hw);
            let painted = frame(&mut r, walled, Some(MASK));
            assert_eq!(r.stats().tnl.pc_gpu_draws > 0, hw, "{what}");
            assert!(painted != *bare, "{what}, hardware {hw}: nothing changed");
            let off = worst(&painted, surf);
            assert!(off <= 2, "{what}, hardware {hw}: {off} steps of 255 off");
            // The same instance without its mask is the model again.
            assert!(
                frame(&mut r, walled, None) == *bare,
                "{what}, hardware {hw}: the paint stayed"
            );
        }
    }
    // A mask that goes lets its streams go.
    r.set_hw_tnl(true);
    r.remove_mask(MASK);
    assert!(frame(&mut r, walled, Some(MASK)) == bare[0]);
}

#[test]
fn what_paint_cannot_change_keeps_its_frame() {
    let _gpu = gpu();
    let Some((mut r, walled, plain)) = renderer() else {
        return;
    };
    // A mask that says what the model does, and one of another model.
    assert!(r.upload_mask(MASK, &mask_blob(walled, &OWN)));
    assert!(r.upload_mask(MASK + 1, &mask_blob(plain, &[[2, 0, 255, 0]; 3])));
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let bare = frame(&mut r, walled, None);
        assert!(frame(&mut r, walled, Some(MASK)) == bare, "hardware {hw}");
        assert!(
            frame(&mut r, walled, Some(MASK + 1)) == bare,
            "hardware {hw}"
        );
        assert_eq!(r.stats().tnl.pc_gpu_draws > 0, hw);
        // An entry changes no color of a model without a palette, and it
        // stays on its path.
        let bare = frame(&mut r, plain, None);
        assert!(
            frame(&mut r, plain, Some(MASK + 1)) == bare,
            "hardware {hw}"
        );
        assert_eq!(r.stats().tnl.pc_gpu_draws > 0, hw);
    }
}

#[test]
fn a_console_profile_adds_only_what_the_paint_adds() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::N64) else {
        return;
    };
    // The twin: no `SURF`, the model's own dirt in its colors already.
    let twin = model("models/walled");
    r.upload_mesh(twin, mesh(false));
    let own = [[0, 200, 255, 0]; 3];
    let bare = frame(&mut r, twin, None);
    let blob = |painted: [[u8; 4]; 3]| {
        let mut blob = mask_blob(twin, &painted);
        push_mask(&mut blob, own_section(twin), &own);
        blob
    };
    assert!(r.upload_mask(MASK, &blob([[2, 200, 255, 0]; 3])));
    assert!(
        frame(&mut r, twin, Some(MASK)) == bare,
        "the dirt went on twice"
    );
    assert!(r.upload_mask(MASK, &blob([[0, 255, 255, 0]; 3])));
    assert!(frame(&mut r, twin, Some(MASK)) != bare, "the painted dirt");
}

/// Painted instances of one mesh, each with its own mask, and an unpainted
/// one, in one frame: each draws as a mesh holding those surfaces, lit, in the
/// classic light and in the linear one.
#[test]
fn painted_instances_of_a_frame_each_keep_their_own_surfaces() {
    let _gpu = gpu();
    let Some((mut r, walled, _)) = renderer() else {
        return;
    };
    let surfaces = [[[2, 0, 255, 0]; 3], [[1, 255, 255, 0]; 3]];
    let [a, b] = ["models/a", "models/b"].map(model);
    for (i, (reference, surf)) in [a, b].into_iter().zip(surfaces).enumerate() {
        r.upload_mesh(reference, mesh_of(Some(surf)));
        assert!(r.upload_mask(MASK + i as u32, &mask_blob(walled, &surf)));
    }
    let lit = ModelParams {
        shading: Shading::Gouraud,
        double_sided: true,
        ..ModelParams::DEFAULT
    };
    let draw = |r: &mut PcRenderer, draws: [(ModelId, Option<u32>); 3], linear: bool| {
        r.begin_frame(Color::BLACK);
        r.set_camera(&camera());
        r.set_linear_light(linear.then_some(&LinearLight::DEFAULT));
        for ((id, mask), x) in draws.into_iter().zip([-1.0, 0.0, 1.0]) {
            let small = Vec3::new(0.4, 0.4, 0.4);
            let at = Mat34::from_trs(Vec3::new(x, 0.0, 0.0), Quat::IDENTITY, small);
            r.set_draw_mask(mask);
            r.draw_model_matrix(id, &at, Material::VertexLit, &lit);
        }
        r.set_draw_mask(None);
        r.end_frame();
        r.read_offscreen()
    };
    let mut classic = [Vec::new(), Vec::new()];
    for linear in [false, true] {
        for (path, hw) in [true, false].into_iter().enumerate() {
            r.set_hw_tnl(hw);
            let painted = [
                (walled, Some(MASK)),
                (walled, Some(MASK + 1)),
                (walled, None),
            ];
            let painted = draw(&mut r, painted, linear);
            assert_eq!(r.stats().tnl.pc_gpu_draws == 3, hw);
            let want = draw(&mut r, [(a, None), (b, None), (walled, None)], linear);
            assert!(painted == want, "hardware {hw}, linear {linear}");
            match linear {
                false => classic[path] = want,
                true => assert!(want != classic[path], "no linear light: hardware {hw}"),
            }
        }
    }
}

/// A painted instance's surface stream is video memory like a mesh: counted,
/// held to the upload budget, and gone with its mesh.
#[test]
fn a_painted_instances_stream_is_counted_budgeted_and_let_go() {
    let _gpu = gpu();
    let Some((mut r, walled, _)) = renderer() else {
        return;
    };
    r.set_hw_tnl(true);
    frame(&mut r, walled, None);
    let (bare, made) = (r.video_memory().meshes, r.mesh_buffers_created());
    assert!(r.upload_mask(MASK, &mask_blob(walled, &[[2, 0, 255, 0]; 3])));
    frame(&mut r, walled, Some(MASK));
    // Three corners of eight bytes.
    assert_eq!(r.video_memory().meshes, bare + 24);
    assert_eq!(r.mesh_buffers_created(), made + 1);
    // The mesh again: its streams were over the one that went.
    r.upload_mesh(walled, mesh(true));
    frame(&mut r, walled, None);
    assert_eq!(r.video_memory().meshes, bare);

    // Two new masks in a frame, and room for one: the other's draw waits.
    r.set_mesh_upload_budget(Some(1));
    assert!(r.upload_mask(MASK, &mask_blob(walled, &[[2, 0, 255, 0]; 3])));
    assert!(r.upload_mask(MASK + 1, &mask_blob(walled, &[[1, 0, 255, 0]; 3])));
    r.begin_frame(Color::BLACK);
    r.set_camera(&camera());
    for mask in [MASK, MASK + 1] {
        r.set_draw_mask(Some(mask));
        r.draw_model_matrix(walled, &Mat34::IDENTITY, Material::VertexLit, &params());
    }
    r.set_draw_mask(None);
    r.end_frame();
    assert_eq!(r.frame_times().meshes_waiting, 1);
    assert_eq!(r.video_memory().meshes, bare + 24);
}
