//! A layered wall whose layer keeps its height in alpha, seen from a
//! distance (issue #239): with `MipAlpha::Data` it is as light, and as
//! contrasted, as its full-size texture; weighted by the height, its low,
//! dark mortar fades out. Measured in linear light, on both T&L paths.
//! GPU-gated like the goldens.

use trino_core::access::color::to_linear;
use trino_core::layers::{LayerBlend, SurfaceLayer, SurfaceLayers};
use trino_core::mip::MipAlpha;
use trino_core::render3d::Camera3;
use trino_core::{
    Color, DynVertex, DynamicMesh, Mat34, Material, ModelId, ModelParams, Renderer, Shading,
    SpriteId, TexFilter, Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const WALL: ModelId = ModelId(71);
const BASE: SpriteId = SpriteId(71);
const LAYER: SpriteId = SpriteId(72);
const FULL: SpriteId = SpriteId(73);
/// The texture's side, and the frame's.
const SIDE: u32 = 256;
const VIEW: u32 = 256;

/// Lit brick faces, and a dark mortar whose height is `mortar_alpha`.
fn bricks(mortar_alpha: u8) -> Vec<u8> {
    (0..SIDE * SIDE)
        .flat_map(|i| {
            let (x, y) = (i % SIDE, i / SIDE);
            let row = y / 32;
            if y % 32 < 6 || (x + row * 32) % 64 < 6 {
                [70, 64, 60, mortar_alpha]
            } else {
                let v = ((x + row * 32) / 64 * 37 + row * 23) % 40;
                [180 + v as u8, 100 + v as u8, 80, 255]
            }
        })
        .collect()
}

/// Mean light and contrast (standard deviation over mean).
fn light(px: &[u8]) -> (f32, f32) {
    let y: Vec<f32> = px
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| 0.2126 * to_linear(p[0]) + 0.7152 * to_linear(p[1]) + 0.0722 * to_linear(p[2]))
        .collect();
    let mean = y.iter().sum::<f32>() / y.len() as f32;
    let var = y.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / y.len() as f32;
    (mean, var.sqrt() / mean)
}

/// A wall filling the view, its texture repeating 4 times across it: 4
/// texels to a pixel.
fn wall(r: &mut PcRenderer) -> Vec<u8> {
    r.begin_frame(Color::BLACK);
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 0.0, -10.0),
        target: Vec3::new(0.0, 0.0, 0.0),
        fov_y: 90f32.to_radians(),
        ..Camera3::DEFAULT
    });
    let set = SurfaceLayers::new(FULL, 1.0).with(
        0,
        SurfaceLayer::new(LAYER, 1.0, LayerBlend::Height { sharpness: 160 }),
    );
    let params = ModelParams {
        shading: Shading::Unlit,
        texture: Some(BASE),
        filter: TexFilter::Bilinear,
        layers: r.surface_layers(&set),
        double_sided: true,
        ..ModelParams::DEFAULT
    };
    r.draw_model_matrix(WALL, &Mat34::IDENTITY, Material::VertexLit, &params);
    r.end_frame();
    r.read_offscreen()
}

#[test]
fn a_far_layered_wall_keeps_its_textures_light_and_contrast() {
    let mut r = match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(r) => r,
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            return eprintln!("skipping: {e}");
        }
    };
    r.set_internal_size(VIEW, VIEW);
    let corner = |x: f32, y: f32| DynVertex {
        uv: Vec2::new(x / 5.0, y / 5.0),
        ..DynVertex::new(
            Vec3::new(x, y, 0.0),
            Vec3::new(0.0, 0.0, -1.0),
            Color::WHITE,
        )
    };
    let v = [
        corner(-20.0, -20.0),
        corner(20.0, -20.0),
        corner(20.0, 20.0),
        corner(-20.0, 20.0),
    ];
    let mesh = DynamicMesh::new(&v, &[0, 1, 2, 0, 2, 3]).textured(BASE);
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut blob).unwrap();
    r.upload_mesh(WALL, blob);
    let flat = |c: [u8; 4]| [c; (SIDE * SIDE) as usize].concat();
    r.upload_sprite_mipmapped(BASE, SIDE, SIDE, &flat([0, 0, 255, 255]));
    r.upload_sprite_mipmapped(FULL, SIDE, SIDE, &flat([255, 0, 0, 255]));

    let (full, _) = light(&bricks(32));
    for gpu in [true, false] {
        r.set_hw_tnl(gpu);
        // The same wall with nothing for the alpha to weigh.
        r.upload_sprite_mipmapped(LAYER, SIDE, SIDE, &bricks(255));
        let (_, contrast) = light(&wall(&mut r));
        r.upload_sprite_mipmapped_with(LAYER, SIDE, SIDE, &bricks(32), MipAlpha::Data);
        let data = light(&wall(&mut r));
        r.upload_sprite_mipmapped(LAYER, SIDE, SIDE, &bricks(32));
        let weighted = light(&wall(&mut r));
        let said = format!(
            "gpu={gpu}: full {full:.4}, contrast {contrast:.4}; data {data:?}, \
             weighted {weighted:?}"
        );
        eprintln!("{said}");
        assert!((data.0 / full - 1.0).abs() < 0.01, "light: {said}");
        assert!((data.1 / contrast - 1.0).abs() < 0.01, "contrast: {said}");
        // What the option is for: the default is lighter and flatter.
        assert!(weighted.0 / full > 1.03, "{said}");
        assert!(weighted.1 / contrast < 0.95, "{said}");
    }
}
