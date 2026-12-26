//! Textures the game writes while it runs (issue #222 item 1, ADR 0086): on
//! screen in the frame that writes them, wherever a `SpriteId` goes and on
//! both T&L paths; nothing uploaded while the version stands; another size, a
//! destroy inside the frame, the ceilings, a handle that is taken, a lost
//! device, and the profiles that make none. GPU-gated like the goldens.

use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
use trino_core::{
    BillboardParams, Caps, Color, DetailTexture, DynVertex, DynamicMesh, Instance, LayerBlend,
    Mat34, Material, ModelId, ModelParams, RenderTarget, Renderer, Shading, SpriteId, SpriteParams,
    SurfaceLayer, SurfaceLayers, TexFilter, TextureImage, TextureRefused, TextureWrite, Vec2, Vec3,
    Vertex2d,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const PAINT: SpriteId = SpriteId::from_path("runtime/paint");
const OTHER: SpriteId = SpriteId::from_path("runtime/other");
const WHITE: SpriteId = SpriteId(1);
const SHEET: ModelId = ModelId(1);
const BACK: Color = Color::rgb(10, 20, 30);
const W: u32 = 320;
const H: u32 = 240;

fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

/// A 2 m sheet at the origin, facing the camera, its texture upright.
fn sheet() -> ([DynVertex; 4], [u16; 6]) {
    let n = Vec3::new(0.0, 0.0, -1.0);
    let v = [(-1.0, -1.0), (-1.0, 1.0), (1.0, 1.0), (1.0, -1.0)].map(|(x, y)| DynVertex {
        uv: Vec2::new(x * 0.5 + 0.5, 0.5 - y * 0.5),
        ..DynVertex::new(Vec3::new(x, y, 0.0), n, Color::WHITE)
    });
    (v, [0, 1, 2, 0, 2, 3])
}

fn renderer(profile: SimProfile) -> Option<PcRenderer> {
    let mut r = match pollster::block_on(PcRenderer::new_headless(profile)) {
        Ok(r) => r,
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping GPU test: {e}");
            return None;
        }
    };
    r.set_internal_size(W, H);
    r.upload_sprite(WHITE, 2, 2, &[255; 16]);
    let (v, i) = sheet();
    let mesh = DynamicMesh {
        uvs: true,
        ..DynamicMesh::new(&v, &i)
    };
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut blob).unwrap();
    r.upload_mesh(SHEET, blob);
    Some(r)
}

/// `w` × `h` of one color.
fn solid(w: u32, h: u32, c: [u8; 4]) -> Vec<u8> {
    c.repeat((w * h) as usize)
}

fn write(
    r: &mut PcRenderer,
    id: SpriteId,
    (width, height): (u32, u32),
    rgba: &[u8],
    version: u64,
) -> Result<TextureWrite, TextureRefused> {
    let image = TextureImage {
        width,
        height,
        rgba,
    };
    r.write_texture(id, &image, version)
}

fn frame(r: &mut PcRenderer, draw: impl FnOnce(&mut PcRenderer)) -> Vec<u8> {
    r.begin_frame(BACK);
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 0.0, -2.0),
        target: Vec3::ZERO,
        ..Camera3::DEFAULT
    });
    r.set_light(&DEFAULT_LIGHT);
    draw(r);
    r.end_frame();
    r.read_offscreen()
}

fn px(img: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * W + x) * 4) as usize;
    [img[i], img[i + 1], img[i + 2]]
}

fn middle(img: &[u8]) -> [u8; 3] {
    px(img, W / 2, H / 2)
}

fn painted(texture: SpriteId) -> ModelParams {
    ModelParams {
        texture: Some(texture),
        filter: TexFilter::Point,
        shading: Shading::Unlit,
        ..ModelParams::DEFAULT
    }
}

/// Everywhere a texture's handle goes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Sprite,
    SpriteBilinear,
    Triangles,
    Model,
    Instances,
    Mesh,
    Billboard,
    Detail,
    Layer,
}

const WAYS: [Way; 9] = [
    Way::Sprite,
    Way::SpriteBilinear,
    Way::Triangles,
    Way::Model,
    Way::Instances,
    Way::Mesh,
    Way::Billboard,
    Way::Detail,
    Way::Layer,
];

/// Draw `t` over the middle of the screen.
fn show(r: &mut PcRenderer, way: Way, t: SpriteId) {
    static LAYERS: SurfaceLayers =
        SurfaceLayers::new(WHITE, 1.0).with(0, SurfaceLayer::new(PAINT, 1.0, LayerBlend::Multiply));
    let id = Mat34::IDENTITY;
    let at = Vec2::new(W as f32 / 2.0, H as f32 / 2.0);
    let vertex = Material::VertexLit;
    match way {
        Way::Sprite | Way::SpriteBilinear => {
            let params = SpriteParams {
                scale: Vec2::new(40.0, 40.0),
                filter: match way {
                    Way::Sprite => TexFilter::Point,
                    _ => TexFilter::Bilinear,
                },
                ..SpriteParams::DEFAULT
            };
            r.draw_sprite(t, at - Vec2::new(20.0, 20.0), &params);
        }
        Way::Triangles => {
            let corner = |x: f32, y: f32| Vertex2d {
                pos: at + Vec2::new(x, y),
                uv: Vec2::new(1.0, 1.0),
                color: Color::WHITE,
            };
            let v = [corner(-50.0, 40.0), corner(50.0, 40.0), corner(0.0, -60.0)];
            r.draw_triangles_2d(Some(t), &v);
        }
        Way::Model => r.draw_model_matrix(SHEET, &id, vertex, &painted(t)),
        Way::Instances => r.draw_model_instances(SHEET, &[Instance::new(id)], &painted(t)),
        Way::Mesh => {
            let (v, i) = sheet();
            r.draw_mesh(&DynamicMesh::new(&v, &i).textured(t), &id, &painted(t));
        }
        Way::Billboard => {
            let params = BillboardParams {
                size: Vec2::new(1.0, 1.0),
                ..BillboardParams::DEFAULT
            };
            r.draw_billboard(t, Vec3::ZERO, &params);
        }
        Way::Detail => {
            let params = ModelParams {
                detail: Some(DetailTexture::new(t, 0)),
                ..painted(WHITE)
            };
            r.draw_model_matrix(SHEET, &id, vertex, &params);
        }
        Way::Layer => {
            assert_eq!(t, PAINT);
            let params = ModelParams {
                layers: r.surface_layers(&LAYERS),
                ..painted(WHITE)
            };
            r.draw_model_matrix(SHEET, &id, vertex, &params);
        }
    }
}

const COLORS: [[u8; 4]; 4] = [
    [230, 40, 30, 255],
    [20, 210, 60, 255],
    [250, 250, 10, 255],
    [40, 60, 240, 255],
];

/// The frame that writes a picture shows it: the first, and every one after
/// it, in the same texture and (every other time) in one of another size.
#[test]
fn what_a_frame_writes_it_shows() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let mut version = 0;
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for way in WAYS {
            for (k, c) in COLORS.iter().enumerate() {
                version += 1;
                let size = [(4, 4), (4, 4), (8, 2), (3, 5)][k];
                let img = frame(&mut r, |r| {
                    let got = write(r, PAINT, size, &solid(size.0, size.1, *c), version);
                    assert_eq!(got, Ok(TextureWrite::Uploaded));
                    show(r, way, PAINT);
                });
                let got = middle(&img);
                assert!(
                    got.iter().zip(c).all(|(g, w)| g.abs_diff(*w) <= 1),
                    "{way:?}, hw {hw}, picture {k}: {got:?}, not {c:?}"
                );
                let s = r.stats();
                let bytes = size.0 * size.1 * 4;
                assert_eq!((s.texture_uploads, s.texture_upload_bytes), (1, bytes));
                assert_eq!(r.texture_version(PAINT), Some(version));
            }
        }
    }
    assert_eq!(r.sprite_memory().textures, 2, "one texture, and the white");
}

/// The texels land where the picture has them: rows from the top, colors as
/// they are, on a size whose rows the GPU wants padded.
#[test]
fn the_picture_is_the_one_written_texel_by_texel() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let (w, h) = (37u32, 23u32);
    let texel = |x: u32, y: u32, k: u32| [(x * 6) as u8, (y * 10) as u8, (k * 90) as u8, 255];
    for k in 0..3 {
        let rgba: Vec<u8> = (0..w * h).flat_map(|i| texel(i % w, i / w, k)).collect();
        let img = frame(&mut r, |r| {
            write(r, PAINT, (w, h), &rgba, u64::from(k)).unwrap();
            r.draw_sprite(PAINT, Vec2::new(9.0, 7.0), &SpriteParams::DEFAULT);
        });
        for y in 0..h {
            for x in 0..w {
                assert_eq!(px(&img, 9 + x, 7 + y), texel(x, y, k)[..3], "{x}, {y}");
            }
        }
    }
}

/// The version speaks for the pixels: while it stands nothing is read nor
/// uploaded, over many frames; and a new one or another size does upload.
#[test]
fn an_unchanged_version_uploads_nothing() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let (red, green) = (solid(4, 4, COLORS[0]), solid(4, 4, COLORS[1]));
    frame(&mut r, |r| {
        assert_eq!(write(r, PAINT, (4, 4), &red, 7), Ok(TextureWrite::Uploaded));
    });
    for _ in 0..5 {
        let img = frame(&mut r, |r| {
            // (Green on purpose: were it read, it would show.)
            let got = write(r, PAINT, (4, 4), &green, 7);
            assert_eq!(got, Ok(TextureWrite::Unchanged));
            show(r, Way::Model, PAINT);
        });
        assert_eq!(middle(&img), COLORS[0][..3]);
        let s = r.stats();
        assert_eq!((s.texture_uploads, s.texture_upload_bytes), (0, 0));
    }
    // Older or newer, another number is another picture.
    let img = frame(&mut r, |r| {
        assert_eq!(
            write(r, PAINT, (4, 4), &green, 6),
            Ok(TextureWrite::Uploaded)
        );
        show(r, Way::Model, PAINT);
    });
    assert_eq!(middle(&img), COLORS[1][..3]);
    // Two in a frame, and one before it began: all counted, the last shown.
    write(&mut r, OTHER, (2, 2), &solid(2, 2, COLORS[2]), 1).unwrap();
    let img = frame(&mut r, |r| {
        write(r, PAINT, (4, 4), &green, 8).unwrap();
        show(r, Way::Model, PAINT);
        write(r, PAINT, (4, 4), &red, 9).unwrap();
    });
    assert_eq!(middle(&img), COLORS[0][..3], "the frame's last picture");
    let s = r.stats();
    assert_eq!(
        (s.texture_uploads, s.texture_upload_bytes),
        (3, 16 + 64 + 64)
    );
    frame(&mut r, |_| {});
    assert_eq!(r.stats().texture_upload_bytes, 0);
}

/// Another size, before or after a draw of the frame, is the same handle's
/// new picture everywhere; the old texture's memory goes.
#[test]
fn a_new_size_replaces_the_texture() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for way in WAYS {
            for (k, size) in [(2, 2), (64, 16), (1, 1), (100, 3)].iter().enumerate() {
                let c = COLORS[k];
                let version = 100;
                let img = frame(&mut r, |r| {
                    // Drawn with the picture before it, then resized.
                    if k % 2 == 1 {
                        show(r, way, PAINT);
                    }
                    let got = write(r, PAINT, *size, &solid(size.0, size.1, c), version);
                    assert_eq!(got, Ok(TextureWrite::Uploaded), "{way:?} {size:?}");
                    if k % 2 == 0 {
                        show(r, way, PAINT);
                    }
                });
                let got = middle(&img);
                assert!(
                    got.iter().zip(c).all(|(g, w)| g.abs_diff(w) <= 1),
                    "{way:?}, hw {hw}, {size:?}: {got:?}, not {c:?}"
                );
                let held = u64::from(size.0 * size.1 * 4) + 16;
                assert_eq!(r.sprite_memory().bytes, held);
            }
        }
    }
}

/// A texture destroyed while a frame uses it is in that frame, whatever drew
/// it and whenever; the next one draws nothing and counts it.
#[test]
fn a_texture_destroyed_in_a_frame_is_still_in_it() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let back = [BACK.r, BACK.g, BACK.b];
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for way in WAYS {
            for draw_first in [true, false] {
                let what = format!("{way:?}, hw {hw}, drawn first: {draw_first}");
                let red = solid(4, 4, COLORS[0]);
                let img = frame(&mut r, |r| {
                    assert_eq!(write(r, PAINT, (4, 4), &red, 1), Ok(TextureWrite::Uploaded));
                    if draw_first {
                        show(r, way, PAINT);
                    }
                    assert!(r.destroy_texture(PAINT), "{what}");
                    assert!(!r.destroy_texture(PAINT), "{what}: once");
                    assert_eq!(r.texture_version(PAINT), None, "{what}");
                    if !draw_first {
                        show(r, way, PAINT);
                    }
                });
                assert_eq!(middle(&img), COLORS[0][..3], "{what}");
                assert_eq!(r.sprite_memory().textures, 1, "{what}: freed");
                // Gone. (A model without its texture is drawn in its colors.)
                if matches!(way, Way::Sprite | Way::SpriteBilinear | Way::Billboard) {
                    let img = frame(&mut r, |r| show(r, way, PAINT));
                    assert_eq!(middle(&img), back, "{what}: after");
                    assert_eq!(r.stats().not_loaded, 1, "{what}");
                }
            }
        }
    }
    // Written again in its last frame, it stays: with its version, for free.
    let red = solid(4, 4, COLORS[0]);
    write(&mut r, PAINT, (4, 4), &red, 5).unwrap();
    frame(&mut r, |r| {
        assert!(r.destroy_texture(PAINT));
        assert_eq!(
            write(r, PAINT, (4, 4), &red, 5),
            Ok(TextureWrite::Unchanged)
        );
        assert_eq!(r.texture_version(PAINT), Some(5));
    });
    let img = frame(&mut r, |r| show(r, Way::Model, PAINT));
    assert_eq!(middle(&img), COLORS[0][..3]);
    // Between two frames it goes before the next.
    assert!(r.destroy_texture(PAINT));
    let img = frame(&mut r, |r| show(r, Way::Sprite, PAINT));
    assert_eq!(middle(&img), back);
    // What was never written, and what the game didn't write.
    assert!(!r.destroy_texture(OTHER) && !r.destroy_texture(WHITE));
    assert_eq!(r.texture_version(WHITE), None);
    frame(&mut r, |_| {});
    assert_eq!(r.sprite_memory().textures, 1);
}

/// Past the count or the memory a write is refused, with its reason, and
/// what is held stays; a destroy gives the room back with the next frame.
#[test]
fn past_the_ceilings_a_write_says_why() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let caps = *r.caps();
    let id = |k: u32| SpriteId(5000 + k);
    let one = solid(1, 1, COLORS[0]);
    let most = u32::from(caps.max_runtime_textures);
    for k in 0..most {
        assert_eq!(
            write(&mut r, id(k), (1, 1), &one, 0),
            Ok(TextureWrite::Uploaded)
        );
    }
    let past = |r: &mut PcRenderer| write(r, id(most), (1, 1), &one, 0);
    assert_eq!(past(&mut r), Err(TextureRefused::Count));
    assert_eq!(r.texture_version(id(most)), None);
    // One that is held still takes a new picture.
    let two = solid(2, 2, COLORS[1]);
    assert_eq!(
        write(&mut r, id(3), (2, 2), &two, 1),
        Ok(TextureWrite::Uploaded)
    );
    let img = frame(&mut r, |r| {
        assert!(r.destroy_texture(id(0)));
        assert_eq!(past(r), Err(TextureRefused::Count), "still in the frame");
        show(r, Way::Model, id(3));
    });
    assert_eq!(middle(&img), COLORS[1][..3]);
    assert_eq!(past(&mut r), Ok(TextureWrite::Uploaded), "its room is back");
    for k in 0..=most {
        r.destroy_texture(id(k));
    }
    frame(&mut r, |_| {});
    assert_eq!(r.sprite_memory().textures, 1);

    // The memory: 16 Mi texels are four of 2048².
    assert_eq!(caps.max_runtime_texels, 4 * 2048 * 2048);
    let big = solid(2048, 2048, COLORS[2]);
    for k in 0..4 {
        let got = write(&mut r, id(k), (2048, 2048), &big, 0);
        assert_eq!(got, Ok(TextureWrite::Uploaded));
    }
    assert_eq!(
        write(&mut r, id(4), (1, 1), &one, 0),
        Err(TextureRefused::Memory)
    );
    // Growing one is refused too, and it keeps its picture and version.
    let bigger = solid(2048, 2049, COLORS[3]);
    let got = write(&mut r, id(0), (2048, 2049), &bigger, 1);
    assert_eq!(got, Err(TextureRefused::Memory));
    assert_eq!(r.texture_version(id(0)), Some(0));
    let img = frame(&mut r, |r| show(r, Way::Model, id(0)));
    assert_eq!(middle(&img), COLORS[2][..3]);
    // Smaller gives room.
    assert_eq!(
        write(&mut r, id(0), (1, 1), &one, 1),
        Ok(TextureWrite::Uploaded)
    );
    assert_eq!(
        write(&mut r, id(4), (1, 1), &one, 0),
        Ok(TextureWrite::Uploaded)
    );
}

/// A size no GPU makes, and pixels of another length: refused before the
/// GPU hears of it, the old picture kept.
#[test]
fn a_bad_image_changes_nothing() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let red = solid(4, 4, COLORS[0]);
    write(&mut r, PAINT, (4, 4), &red, 1).unwrap();
    for (size, len, why) in [
        ((0, 4), 0, TextureRefused::Size),
        ((4, 0), 0, TextureRefused::Size),
        ((1 << 20, 1), 4 << 20, TextureRefused::Size),
        ((u32::MAX, u32::MAX), 0, TextureRefused::Size),
        ((4, 4), 63, TextureRefused::Pixels),
        ((4, 4), 0, TextureRefused::Pixels),
        ((4, 5), 64, TextureRefused::Pixels),
    ] {
        let got = write(&mut r, PAINT, size, &vec![9; len], 2);
        assert_eq!(got, Err(why), "{size:?}, {len} bytes");
    }
    let img = frame(&mut r, |r| show(r, Way::Model, PAINT));
    assert_eq!(middle(&img), COLORS[0][..3]);
    assert_eq!(r.texture_version(PAINT), Some(1));
    assert_eq!(r.stats().texture_uploads, 1);
}

/// A baked sprite and a render target keep their handles; one loaded later
/// under the game's takes it over.
#[test]
fn a_handle_that_is_taken_is_refused() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let red = solid(4, 4, COLORS[0]);
    let target = RenderTarget::new("runtime/target", 16, 16);
    let mut told = Vec::new();
    let img = frame(&mut r, |r| {
        assert!(r.begin_target(&target, Color::rgb(1, 200, 3)));
        r.end_target();
        told.push(write(r, WHITE, (4, 4), &red, 1));
        told.push(write(r, target.sprite, (4, 4), &red, 1));
        show(r, Way::Model, target.sprite);
    });
    assert_eq!(told, [Err(TextureRefused::Taken); 2]);
    assert_eq!(middle(&img), [1, 200, 3]);
    // The other way round the target is refused, and the picture stays.
    let mine = RenderTarget {
        sprite: PAINT,
        ..target
    };
    let img = frame(&mut r, |r| {
        write(r, PAINT, (4, 4), &red, 1).unwrap();
        assert!(!r.begin_target(&mine, Color::BLACK));
        show(r, Way::Model, PAINT);
    });
    assert_eq!(middle(&img), COLORS[0][..3]);
    // An asset loaded over the game's own.
    r.upload_sprite(PAINT, 1, 1, &COLORS[1]);
    assert_eq!(r.texture_version(PAINT), None);
    assert_eq!(
        write(&mut r, PAINT, (4, 4), &red, 2),
        Err(TextureRefused::Taken)
    );
    let img = frame(&mut r, |r| show(r, Way::Model, PAINT));
    assert_eq!(middle(&img), COLORS[1][..3]);
}

/// The pixels say how a model with the texture is drawn, each time they are
/// written over: opaque, a mask (cut at a half by the GPU path, blended by the
/// CPU's) or blended. Every kind after every other, so what the first one was
/// never stays; and over a sheet drawn after it, behind it, which a blended
/// one taken for opaque would hide.
#[test]
fn each_picture_decides_how_it_blends() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let behind = Color::rgb(30, 160, 220);
    // (The GPU path draws opaque models in the order of their textures: the
    // last handle there is comes after the game's.)
    let last = SpriteId(u32::MAX);
    r.upload_sprite(last, 2, 2, &[255; 16]);
    let mut version = 0;
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for first in [255u8, 240, 128] {
            // (The texture is made by `first`, then written in place.)
            r.destroy_texture(PAINT);
            for a in [first, 255, 10, 128, 240, 255, 128, 10, 255] {
                version += 1;
                let c = [250, 100, 50, a];
                let img = frame(&mut r, |r| {
                    write(r, PAINT, (4, 4), &solid(4, 4, c), version).unwrap();
                    show(r, Way::Model, PAINT);
                    let params = ModelParams {
                        tint: behind,
                        ..painted(last)
                    };
                    let at = Mat34::from_rotation_scale_translation(
                        Vec3::ZERO,
                        Vec3::ONE,
                        Vec3::new(0.0, 0.0, 0.5),
                    );
                    r.draw_model_matrix(SHEET, &at, Material::VertexLit, &params);
                });
                let weight = match a {
                    240 if hw => 1.0,
                    10 if hw => 0.0,
                    a => f32::from(a) / 255.0,
                };
                let back = [behind.r, behind.g, behind.b];
                let want: [u8; 3] = std::array::from_fn(|k| {
                    (f32::from(c[k]) * weight + f32::from(back[k]) * (1.0 - weight)).round() as u8
                });
                let got = middle(&img);
                assert!(
                    got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 1),
                    "hw {hw}, first {first}, alpha {a}: {got:?}, not {want:?}"
                );
                // A blending texture is the CPU path's; the rest the GPU's.
                let gpu = [0, if a == 128 { 1 } else { 2 }][usize::from(hw)];
                assert_eq!(r.stats().tnl.pc_gpu_draws, gpu, "hw {hw}, alpha {a}");
            }
        }
    }
}

/// A target's picture is made at its `end_target`: with what was written by
/// then. The screen after it has the frame's last.
#[test]
fn a_render_target_shows_what_was_written_before_its_end() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let target = RenderTarget::new("runtime/target", 32, 32);
    let all = SpriteParams {
        scale: Vec2::new(8.0, 8.0),
        ..SpriteParams::DEFAULT
    };
    let img = frame(&mut r, |r| {
        write(r, PAINT, (4, 4), &solid(4, 4, COLORS[0]), 1).unwrap();
        assert!(r.begin_target(&target, Color::BLACK));
        r.draw_sprite(PAINT, Vec2::ZERO, &all);
        r.end_target();
        write(r, PAINT, (4, 4), &solid(4, 4, COLORS[1]), 2).unwrap();
        r.draw_sprite(target.sprite, Vec2::ZERO, &SpriteParams::DEFAULT);
        r.draw_sprite(PAINT, Vec2::new(64.0, 0.0), &all);
    });
    assert_eq!(px(&img, 16, 16), COLORS[0][..3]);
    assert_eq!(px(&img, 80, 16), COLORS[1][..3]);
}

/// With its device gone a renderer refuses, without a crash and without
/// calling the picture uploaded; the one made after it shows the same version.
#[test]
fn a_lost_device_refuses_and_the_next_renderer_starts_over() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let red = solid(4, 4, COLORS[0]);
    frame(&mut r, |r| {
        write(r, PAINT, (4, 4), &red, 3).unwrap();
        show(r, Way::Model, PAINT);
    });
    r.lose_device();
    for version in [3, 4] {
        let got = write(&mut r, PAINT, (4, 4), &red, version);
        assert_eq!(got, Err(TextureRefused::DeviceLost));
    }
    assert_eq!(r.texture_version(PAINT), None);
    r.destroy_texture(PAINT);
    drop(r);
    let mut r = renderer(SimProfile::Native).unwrap();
    assert_eq!(r.texture_version(PAINT), None);
    let img = frame(&mut r, |r| {
        assert_eq!(write(r, PAINT, (4, 4), &red, 3), Ok(TextureWrite::Uploaded));
        show(r, Way::Model, PAINT);
    });
    assert_eq!(middle(&img), COLORS[0][..3]);
}

/// The consoles' profiles make none, whatever is asked, and a frame that
/// tries is the frame that doesn't.
#[test]
fn the_console_profiles_make_none() {
    let _gpu = gpu();
    for profile in [SimProfile::N64, SimProfile::N3ds] {
        let Some(mut r) = renderer(profile) else {
            return;
        };
        r.set_strict(false);
        assert_eq!(r.caps().max_runtime_textures, 0);
        let plain = frame(&mut r, |r| show(r, Way::Sprite, WHITE));
        let red = solid(4, 4, COLORS[0]);
        let tried = frame(&mut r, |r| {
            for id in [PAINT, WHITE] {
                let got = write(r, id, (4, 4), &red, 1);
                assert_eq!(got, Err(TextureRefused::Unsupported));
                assert!(!r.destroy_texture(id));
                assert_eq!(r.texture_version(id), None);
            }
            show(r, Way::Sprite, PAINT);
            show(r, Way::Sprite, WHITE);
        });
        assert!(plain == tried, "{profile:?}");
        assert_eq!(r.stats().texture_uploads, 0);
        assert_eq!(r.stats().not_loaded, 1);
    }
    assert_eq!(Caps::N64.max_runtime_texels, 0);
}
