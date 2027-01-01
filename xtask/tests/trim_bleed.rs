//! The bleed distance `trim check` predicts (issue #369), rendered: a red
//! strip between green ones, seen head on, sampled a hundredth of a pixel
//! inside the top of its used rows. Up to the distance of the level before
//! the bleeding one the pixel is pure red; at the predicted distance it
//! carries a quarter of its neighbour. GPU-gated like the goldens.

use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
use trino_core::{
    Color, DynVertex, DynamicMesh, Mat34, Material, ModelId, ModelParams, Renderer, Shading,
    SpriteId, TexFilter, Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};
use trino_scene::trim::{TrimLayout, level_distance};

const QUAD: ModelId = ModelId(7);
const SHEET: SpriteId = SpriteId(9);
const SIDE: u32 = 512;
const LINES: u32 = 270;

fn layout() -> TrimLayout {
    TrimLayout::parse(
        r#"(size: (512, 512), density: 256,
            strips: [
                (name: "above", y: 0, h: 128, pad: 8),
                (name: "red", y: 128, h: 256, pad: 8),
                (name: "below", y: 384, h: 128, pad: 8),
            ],
            sheets: ["sprites/sheet"])"#,
    )
    .unwrap()
}

fn sheet(layout: &TrimLayout) -> Vec<u8> {
    let red = layout.strip("red").unwrap();
    (0..SIDE)
        .flat_map(|y| {
            let own = (red.y..red.y + red.h).contains(&y);
            let color: [u8; 4] = if own {
                [255, 0, 0, 255]
            } else {
                [0, 255, 0, 255]
            };
            std::iter::repeat_n(color, SIDE as usize).flatten()
        })
        .collect()
}

/// A quad facing the camera `d` metres away on the red strip's used rows at
/// the layout's density, its top edge 0.01 px above the center of pixel row
/// 130.
fn quad(layout: &TrimLayout, d: f32) -> Vec<u8> {
    let (top, bottom) = layout.strip("red").unwrap().used();
    let per_pixel = d * 30f32.to_radians().tan() / (LINES as f32 / 2.0);
    let y1 = (LINES as f32 / 2.0 - (130.5 - 0.01)) * per_pixel;
    let y0 = y1 - (bottom - top) as f32 / layout.density;
    let n = Vec3::new(0.0, 0.0, -1.0);
    let corner = |x: f32, y: f32, u: f32, row: u32| DynVertex {
        uv: Vec2::new(u, row as f32 / SIDE as f32),
        ..DynVertex::new(Vec3::new(x, y, d), n, Color::rgb(255, 255, 255))
    };
    // One metre of the sheet's two is one metre of the quad.
    let v = [
        corner(-0.5, y1, 0.25, top),
        corner(0.5, y1, 0.75, top),
        corner(0.5, y0, 0.75, bottom),
        corner(-0.5, y0, 0.25, bottom),
    ];
    let i = [0u16, 1, 2, 0, 2, 3];
    let mesh = DynamicMesh::new(&v, &i).textured(SHEET);
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    assert_eq!(mesh.write_tmdl(&mut blob), Ok(blob.len()));
    blob
}

/// The pixel just inside the quad's top, and one in its middle.
fn probe(r: &mut PcRenderer, layout: &TrimLayout, d: f32) -> ([u8; 3], [u8; 3]) {
    r.upload_mesh(QUAD, quad(layout, d));
    r.begin_frame(Color::rgb(0, 0, 0));
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 0.0, 0.0),
        target: Vec3::new(0.0, 0.0, 10.0),
        fov_y: 60f32.to_radians(),
        ..Camera3::DEFAULT
    });
    r.set_light(&DEFAULT_LIGHT);
    let params = ModelParams {
        shading: Shading::Unlit,
        texture: Some(SHEET),
        filter: TexFilter::Bilinear,
        double_sided: true,
        ..ModelParams::DEFAULT
    };
    r.draw_model_matrix(QUAD, &Mat34::IDENTITY, Material::VertexLit, &params);
    r.end_frame();
    let px = r.read_offscreen();
    let at = |x: u32, y: u32| {
        let i = ((y * 480 + x) * 4) as usize;
        [px[i], px[i + 1], px[i + 2]]
    };
    (at(240, 130), at(240, 132))
}

#[test]
fn a_strip_bleeds_where_trim_check_says() {
    let mut r = match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(r) => r,
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            return;
        }
    };
    r.set_internal_size(480, LINES);
    let layout = layout();
    r.upload_sprite_mipmapped(SHEET, SIDE, SIDE, &sheet(&layout));

    // What `trim check` says: levels 512..4, padding 8, so level 5.
    let levels = trino_core::mip::levels(SIDE, SIDE);
    let strip = layout.strip("red").unwrap();
    assert_eq!(layout.bleed_level(strip, 1.0, levels), Some(5));
    let at = |level| level_distance(level, 256.0, LINES, 60.0) as f32;
    let (from, full) = (at(4), at(5));

    let mut seen = Vec::new();
    for d in [from * 0.5, from * 0.97, (from * full).sqrt(), full] {
        let (edge, middle) = probe(&mut r, &layout, d);
        println!("{d:.1} m: edge {edge:?}, middle {middle:?}");
        assert!(
            middle[0] > 250 && middle[1] < 5,
            "{d} m: the middle {middle:?}"
        );
        seen.push(edge[1]);
    }
    // Nothing of the neighbour up to the predicted distance.
    assert!(
        seen[0] <= 2 && seen[1] <= 2,
        "bleeds before {from:.1} m: {seen:?}"
    );
    // Half way into level 5, and all of it: a quarter of the neighbour.
    assert!((16..=48).contains(&seen[2]), "half a level in: {seen:?}");
    assert!((48..=80).contains(&seen[3]), "at {full:.1} m: {seen:?}");
}
