//! PC BCn textures (#52 phase 3) through the runner's upload path: a
//! sprite baked as BC1, BC3 or BC7 goes to the GPU as blocks where it
//! samples BC, and as those blocks decoded where it doesn't
//! (`PcRenderer::set_bc(false)`, like `TRINO_BC=0` or a GPU without BC) —
//! and both draw the same picture.

use std::path::Path;

use trino_asset_pipeline::{BcFormat, LoadedSprite, Platform, bake_all, load_dir};
use trino_core::mip::MipAlpha;
use trino_core::render3d::Camera3;
use trino_core::{
    Color, DynVertex, DynamicMesh, Mat34, ModelParams, Renderer, Shading, SpriteId, SpriteParams,
    TexFilter, Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const SIDE: u32 = 32;

fn write_png(path: &Path, rgba: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut enc = png::Encoder::new(std::fs::File::create(path).unwrap(), SIDE, SIDE);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(rgba).unwrap();
}

/// A smooth color field; `alpha` adds a vertical ramp.
fn master(alpha: bool) -> Vec<u8> {
    (0..SIDE * SIDE)
        .flat_map(|i| {
            let (x, y) = (i % SIDE, i / SIDE);
            let a = if alpha { (y * 8 + 7) as u8 } else { 255 };
            [(x * 8) as u8, (y * 4 + 60) as u8, (200 - x * 3) as u8, a]
        })
        .collect()
}

/// Bake three sprites, one per BC format, and load them back.
fn sprites(dir: &Path) -> Vec<LoadedSprite> {
    let root = dir.join("assets");
    write_png(&root.join("shared/sprites/opaque.png"), &master(false));
    write_png(&root.join("shared/sprites/alpha.png"), &master(true));
    std::fs::write(
        root.join("manifest.toml"),
        "version = 1\n\
         [sprites.bc1]\nfile = \"sprites/opaque.png\"\nformats = { n64 = \"RGBA5551\", pc = \"BC1\" }\n\
         [sprites.bc3]\nfile = \"sprites/alpha.png\"\nformats = { n64 = \"RGBA5551\", pc = \"BC3\" }\n\
         [sprites.bc7]\nfile = \"sprites/alpha.png\"\nformats = { n64 = \"RGBA5551\", pc = \"BC7\" }\n",
    )
    .unwrap();
    let out = dir.join("baked");
    bake_all(&root, Platform::Pc, &out).unwrap_or_else(|e| panic!("{e}"));
    let mut s = load_dir(&out, None).unwrap().sprites;
    s.sort_by_key(|s| s.logical.clone());
    s
}

/// Upload through the runner and draw each sprite at 1:1 side by side.
fn render(r: &mut PcRenderer, sprites: &[LoadedSprite]) -> Vec<u8> {
    for s in sprites {
        trino_runner_pc::upload_sprite(r, s, Platform::Pc);
    }
    r.begin_frame(Color::rgb(30, 30, 30));
    for (i, s) in sprites.iter().enumerate() {
        let pos = Vec2::new(8.0 + i as f32 * 40.0, 8.0);
        r.draw_sprite(SpriteId(s.id), pos, &SpriteParams::DEFAULT);
    }
    r.end_frame();
    r.read_offscreen()
}

fn renderer() -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(r) => Some(r),
        Err(e) => {
            eprintln!("skipping: no GPU ({e})");
            None
        }
    }
}

#[test]
fn bc_uploads_draw_like_their_decoded_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let sprites = sprites(dir.path());
    let formats: Vec<BcFormat> = sprites
        .iter()
        .map(|s| s.compressed.as_ref().unwrap().format)
        .collect();
    assert_eq!(formats, [BcFormat::Bc1, BcFormat::Bc3, BcFormat::Bc7]);
    let (Some(mut gpu), Some(mut cpu)) = (renderer(), renderer()) else {
        return;
    };
    let bc_bytes: u64 = sprites
        .iter()
        .map(|s| s.compressed.as_ref().unwrap().data.len() as u64)
        .sum();

    // Forced off: decoded RGBA8, 4 bytes a texel.
    cpu.set_bc(false);
    assert!(!cpu.supports_bc());
    let fallback = render(&mut cpu, &sprites);
    let m = cpu.sprite_memory();
    assert_eq!((m.compressed, m.bytes), (0, 3 * (SIDE * SIDE * 4) as u64));

    let blocks = render(&mut gpu, &sprites);
    let m = gpu.sprite_memory();
    if gpu.supports_bc() {
        assert_eq!((m.compressed, m.compressed_bytes), (3, bc_bytes));
        assert_eq!(bc_bytes, 32 * 32 / 2 + 2 * 32 * 32, "BC1 4 bits, BC3/BC7 8");
    } else {
        eprintln!("this GPU has no BC: both renders took the fallback");
        assert_eq!(m.compressed, 0);
    }
    // Same picture: the GPU's BC decoder against bcdec's (BC1's 1/3 and
    // 2/3 points round differently between vendors, within a few levels).
    let (w, _) = gpu.internal_size();
    let mut worst = 0;
    for y in 8..8 + SIDE {
        for x in 8..8 + 3 * 40 {
            let o = ((y * w + x) * 4) as usize;
            for c in 0..4 {
                worst = worst.max((blocks[o + c] as i32 - fallback[o + c] as i32).abs());
            }
        }
    }
    assert!(worst <= 4, "BC upload vs decoded fallback: off by {worst}");

    // The fallback is exactly the decoded blocks: the opaque BC1 sprite
    // drawn 1:1 shows them texel for texel.
    let decoded = sprites[0].pc_pixels();
    for y in 0..SIDE {
        for x in 0..SIDE {
            let o = (((y + 8) * w + x + 8) * 4) as usize;
            let t = ((y * SIDE + x) * 4) as usize;
            assert_eq!(fallback[o..o + 3], decoded[t..t + 3], "texel {x},{y}");
        }
    }

    // `set_bc(true)` comes back only where the device has BC.
    gpu.set_bc(true);
    cpu.set_bc(true);
    assert_eq!(cpu.supports_bc(), gpu.supports_bc());
}

/// Light stones with a dark, low mortar: the height is the alpha.
fn stones() -> Vec<u8> {
    (0..SIDE * SIDE)
        .flat_map(|i| {
            let (x, y) = (i % SIDE, i / SIDE);
            if x % 8 < 3 || y % 8 < 3 {
                [60, 40, 30, 32]
            } else {
                [220, 200, 180, 255]
            }
        })
        .collect()
}

/// A wall over the whole view, 8 texels to a pixel: only the small levels
/// of the texture's chain show.
fn far_wall(r: &mut PcRenderer, texture: SpriteId) -> Vec<u8> {
    let corner = |x: f32, y: f32| DynVertex {
        uv: Vec2::new(x, y),
        ..DynVertex::new(
            Vec3::new(x, y, 0.0),
            Vec3::new(0.0, 0.0, -1.0),
            Color::WHITE,
        )
    };
    let v = [
        corner(-16.0, -16.0),
        corner(16.0, -16.0),
        corner(16.0, 16.0),
        corner(-16.0, 16.0),
    ];
    let mesh = DynamicMesh::new(&v, &[0, 1, 2, 0, 2, 3]).textured(texture);
    r.begin_frame(Color::BLACK);
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 0.0, -16.0),
        target: Vec3::new(0.0, 0.0, 0.0),
        fov_y: 90f32.to_radians(),
        ..Camera3::DEFAULT
    });
    let params = ModelParams {
        shading: Shading::Unlit,
        texture: Some(texture),
        filter: TexFilter::Bilinear,
        double_sided: true,
        ..ModelParams::DEFAULT
    };
    r.draw_mesh(&mesh, &Mat34::IDENTITY, &params);
    r.end_frame();
    r.read_offscreen()
}

/// `mip_alpha = "data"` where the chain is made at upload: blocks decoded
/// for a GPU without BC, and a sprite baked as RGBA8.
#[test]
fn a_chain_made_at_upload_is_the_one_the_sprite_asks_for() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("assets");
    write_png(&root.join("shared/sprites/stones.png"), &stones());
    let sprite = |name: &str, format: &str, alpha: &str| {
        format!(
            "[sprites.{name}]\nfile = \"sprites/stones.png\"\nmipmaps = true\n\
             mip_alpha = \"{alpha}\"\nformats = {{ n64 = \"RGBA5551\", pc = \"{format}\" }}\n"
        )
    };
    let manifest = [
        "version = 1\n".to_string(),
        sprite("a", "BC7", "data"),
        sprite("b", "BC7", "opacity"),
        sprite("c", "RGBA8", "data"),
        sprite("d", "RGBA8", "opacity"),
    ];
    std::fs::write(root.join("manifest.toml"), manifest.concat()).unwrap();
    let out = dir.path().join("baked");
    bake_all(&root, Platform::Pc, &out).unwrap_or_else(|e| panic!("{e}"));
    let mut sprites = load_dir(&out, None).unwrap().sprites;
    sprites.sort_by_key(|s| s.logical.clone());
    let blocks: Vec<bool> = sprites.iter().map(|s| s.compressed.is_some()).collect();
    assert_eq!(blocks, [true, true, false, false]);

    let Some(mut r) = renderer() else {
        return;
    };
    r.set_internal_size(32, 32);
    r.set_bc(false);
    let made = SpriteId(1);
    for (s, asked, other) in [
        (&sprites[0], MipAlpha::Data, MipAlpha::Opacity),
        (&sprites[1], MipAlpha::Opacity, MipAlpha::Data),
        (&sprites[2], MipAlpha::Data, MipAlpha::Opacity),
        (&sprites[3], MipAlpha::Opacity, MipAlpha::Data),
    ] {
        trino_runner_pc::upload_sprite(&mut r, s, Platform::Pc);
        let got = far_wall(&mut r, SpriteId(s.id));
        let px = s.pc_pixels();
        r.upload_sprite_mipmapped_with(made, SIDE, SIDE, &px, asked);
        assert_eq!(got, far_wall(&mut r, made), "{}", s.logical);
        // And the wall tells one chain from the other.
        r.upload_sprite_mipmapped_with(made, SIDE, SIDE, &px, other);
        let wrong = far_wall(&mut r, made);
        let apart = got.iter().zip(&wrong).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(apart > Some(8), "{}: {apart:?} apart", s.logical);
    }
}

/// A fence: binary alpha, which the GPU path cuts at half.
fn fence() -> Vec<u8> {
    let mut px = master(false);
    for (i, p) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        p[3] = if i % 8 < 4 { 0 } else { 255 };
    }
    px
}

/// A frame of every sprite: near and flat, and on the far wall with its
/// chain. Its transparent parts show what the alpha class picked.
fn frames(r: &mut PcRenderer, sprites: &[LoadedSprite]) -> Vec<Vec<u8>> {
    let mut out = vec![render(r, sprites)];
    out.extend(sprites.iter().map(|s| far_wall(r, SpriteId(s.id))));
    out
}

/// Issue #309: a package's sprites are their BC blocks, with no master. The
/// frame is the one a development bake draws, on both T&L paths, where the
/// GPU samples BC and where it doesn't.
#[test]
fn a_package_of_blocks_alone_draws_the_same_frame() {
    use trino_asset_pipeline::{BakeOptions, bake_with_options};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("assets");
    let mut manifest = "version = 1\n".to_string();
    for (name, px, format, more) in [
        ("solid", master(false), "BC1", ""),
        ("fence", fence(), "BC7", "mipmaps = true\n"),
        ("smoke", master(true), "BC3", ""),
        (
            "stones",
            stones(),
            "BC7",
            "mipmaps = true\nmip_alpha = \"data\"\n",
        ),
    ] {
        write_png(&root.join(format!("shared/sprites/{name}.png")), &px);
        manifest += &format!(
            "[sprites.{name}]\nfile = \"sprites/{name}.png\"\n{more}\
             formats = {{ n64 = \"RGBA5551\", pc = \"{format}\" }}\n"
        );
    }
    std::fs::write(root.join("manifest.toml"), manifest).unwrap();
    let load = |name: &str, opts: BakeOptions| {
        let out = dir.path().join(name);
        bake_with_options(&root, Platform::Pc, &out, opts).unwrap_or_else(|e| panic!("{e}"));
        let mut s = load_dir(&out, None).unwrap().sprites;
        s.sort_by_key(|s| s.logical.clone());
        s
    };
    let dev = load("dev", BakeOptions::dev(2));
    let lean = load("lean", BakeOptions::for_pc_package("native", 2));
    assert!(dev.iter().all(|s| !s.rgba.is_empty()));
    assert!(lean.iter().all(|s| s.rgba.is_empty()));

    for bc in [true, false] {
        for gpu in [true, false] {
            let (Some(mut a), Some(mut b)) = (renderer(), renderer()) else {
                return;
            };
            for r in [&mut a, &mut b] {
                r.set_bc(bc);
                r.set_hw_tnl(gpu);
            }
            let (want, got) = (frames(&mut a, &dev), frames(&mut b, &lean));
            for (i, (want, got)) in want.iter().zip(&got).enumerate() {
                assert!(want == got, "frame {i} differs (bc {bc}, gpu T&L {gpu})");
                assert!(
                    want.as_chunks::<4>().0.iter().any(|p| p[..3] != want[..3]),
                    "frame {i} shows nothing"
                );
            }
            // The textures take the same memory: blocks, or 4 bytes a texel.
            assert_eq!(a.sprite_memory().bytes, b.sprite_memory().bytes);
            assert_eq!(b.sprite_memory().compressed > 0, b.supports_bc());
        }
    }
}
