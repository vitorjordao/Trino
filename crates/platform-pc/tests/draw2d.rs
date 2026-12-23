//! Per-glyph text, the scissor and 2D triangles on the PC renderer (issue
//! #196): a tilted, outlined title against its golden
//! (`tests/golden/pc/title_tilted_outline.png`, `cargo xtask test --bless`),
//! nothing drawn outside a scissor (also under a render scale, MSAA and a
//! render target), triangles in either winding, and the console profiles
//! drawing what the consoles draw.
//!
//! GPU-gated like the goldens: no adapter = skip, unless
//! `TRINO_REQUIRE_GPU` is set.

mod common;

use std::io::Write as _;
use std::path::PathBuf;

use common::*;
use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
use trino_core::{
    Color, FontId, GlyphPose, Material, ModelParams, Rect, RenderTarget, Renderer, SpriteParams,
    StereoSettings, TextAlign, TextFx, TextOutline, TextParams, Transform3, Vec2, Vec3, Vertex2d,
};
use trino_platform_pc::{PcRenderer, SimProfile, StereoView};

const CLEAR: Color = Color::rgb(24, 26, 40);
const WHITE_TEXT: TextParams = TextParams::DEFAULT;

/// One GPU test at a time in this binary (see `local_lights.rs`).
static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn gpu() -> std::sync::MutexGuard<'static, ()> {
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

/// A renderer with the fixture project's assets.
fn fixture(profile: SimProfile) -> Option<PcRenderer> {
    let mut r = headless(profile)?;
    let dir = tempfile::tempdir().unwrap();
    upload(&bake_project(dir.path()), &mut r, None);
    Some(r)
}

fn frame(r: &mut PcRenderer, draw: impl FnOnce(&mut PcRenderer)) -> Vec<u8> {
    r.begin_frame(CLEAR);
    draw(r);
    r.end_frame();
    r.read_offscreen()
}

fn rgb(c: Color) -> [u8; 3] {
    [c.r, c.g, c.b]
}

fn corners(rect: Rect, color: Color) -> [Vertex2d; 6] {
    let (a, b) = (rect.pos, rect.pos + rect.size);
    let (tr, bl) = (Vec2::new(b.x, a.y), Vec2::new(a.x, b.y));
    [a, tr, b, a, b, bl].map(|p| Vertex2d::new(p, color))
}

fn tilt(g: &trino_core::PlacedGlyph) -> GlyphPose {
    GlyphPose {
        rotation: 6.0_f32.to_radians() * if g.index.is_multiple_of(2) { -1.0 } else { 1.0 },
        offset: Vec2::new(
            (g.word as f32 - (g.line_words - 1) as f32 * 0.5) * 24.0,
            0.0,
        ),
        ..GlyphPose::IDENTITY
    }
}

/// A title in the engine's pixel font, each letter tilted ±6°, the words
/// spread, outlined; a second line turned as a block.
#[test]
fn a_tilted_outlined_title_matches_its_golden() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (root, out) = (dir.path().join("assets"), dir.path().join("baked"));
    std::fs::create_dir_all(root.join("shared/fonts")).unwrap();
    std::fs::write(
        root.join("manifest.toml"),
        "version = 1\n[fonts.title]\nfile = \"fonts/title.png\"\ncell = [6, 10]\n",
    )
    .unwrap();
    std::fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/shared/fonts/trino5x7.png"),
        root.join("shared/fonts/title.png"),
    )
    .unwrap();
    trino_asset_pipeline::bake_all(&root, trino_asset_pipeline::Platform::Pc, &out).unwrap();
    upload(
        &trino_asset_pipeline::load_dir(&out, None).unwrap(),
        &mut r,
        None,
    );
    let font = FontId::from_path("fonts/title");

    let big = TextParams {
        scale: 8.0,
        tint: Color::rgb(255, 210, 40),
        align: TextAlign::Center,
    };
    let outline = TextOutline {
        width: 4.0,
        color: Color::rgb(160, 20, 30),
    };
    let got = frame(&mut r, |r| {
        let fx = TextFx {
            outline: Some(outline),
            ..TextFx::DEFAULT
        };
        r.draw_text_fx(
            font,
            Vec2::new(320.0, 110.0),
            "BIG TITLE!",
            &big,
            &fx,
            &mut tilt,
        );
        let small = TextParams { scale: 4.0, ..big };
        let block = TextFx {
            rotation: -12.0_f32.to_radians(),
            origin: Vec2::new(0.0, 40.0),
            ..fx
        };
        r.draw_text_fx(
            font,
            Vec2::new(320.0, 270.0),
            "a turned block,\ntwo lines of it",
            &small,
            &block,
            &mut |_| GlyphPose::IDENTITY,
        );
    });
    assert_golden("title_tilted_outline", &got, r.internal_size());
}

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/pc")
}

/// Turned texels land on either side of an edge by the driver's rounding:
/// up to 0.5% of the pixels may differ.
fn assert_golden(name: &str, rgba: &[u8], (w, h): (u32, u32)) {
    let path = golden_dir().join(format!("{name}.png"));
    if std::env::var("TRINO_BLESS").is_ok() {
        write_png(&path, w, h, rgba);
        return;
    }
    let file = std::fs::File::open(&path)
        .unwrap_or_else(|e| panic!("{}: {e} (cargo xtask test --bless)", path.display()));
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .unwrap();
    let mut want = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut want).unwrap();
    assert_eq!((info.width, info.height), (w, h), "{name}: size");
    let far = differing(rgba, &want, 2);
    if far * 200 > (w * h) as usize {
        let actual = golden_dir().join("actual").join(format!("{name}.png"));
        write_png(&actual, w, h, rgba);
        panic!(
            "{name}: {far} pixels differ from the golden; see {}",
            actual.display()
        );
    }
}

fn differing(a: &[u8], b: &[u8], tolerance: u8) -> usize {
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > tolerance))
        .count()
}

#[test]
fn default_fx_is_draw_text_and_consoles_ignore_the_new_calls() {
    let _gpu = gpu();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some(mut r) = fixture(profile) else {
            return;
        };
        let params = TextParams {
            scale: 3.0,
            tint: Color::rgb(0, 255, 0),
            align: TextAlign::Center,
        };
        let at = Vec2::new(100.0, 40.0);
        let plain = frame(&mut r, |r| r.draw_text(font(), at, "AB?\nBA", &params));
        let fx = frame(&mut r, |r| {
            r.draw_text_fx(
                font(),
                at,
                "AB?\nBA",
                &params,
                &TextFx::DEFAULT,
                &mut |_| GlyphPose::IDENTITY,
            )
        });
        assert_eq!(plain, fx, "{profile:?}: default fx");

        let caps = *r.caps();
        let native = profile == SimProfile::Native;
        assert_eq!(
            (caps.text_effects, caps.scissor, caps.triangles_2d),
            (native, native, native)
        );
        let mut glyphs = 0;
        r.text_glyphs(font(), at, "AB?", &params, &mut |_| glyphs += 1);
        assert_eq!(glyphs, if native { 3 } else { 0 }, "{profile:?}");
        if native {
            continue;
        }
        // A console profile: the fx, the scissor and the triangles change
        // no pixel.
        let ignored = frame(&mut r, |r| {
            r.set_scissor(Some(Rect::new(0.0, 0.0, 1.0, 1.0)));
            assert_eq!(r.scissor(), None);
            let fx = TextFx {
                rotation: 0.5,
                outline: Some(TextOutline {
                    width: 3.0,
                    color: Color::rgb(255, 0, 0),
                }),
                ..TextFx::DEFAULT
            };
            r.draw_text_fx(font(), at, "AB?\nBA", &params, &fx, &mut |g| tilt(g));
            r.draw_triangles_2d(
                None,
                &corners(Rect::new(0.0, 0.0, 200.0, 200.0), Color::WHITE),
            );
        });
        assert_eq!(plain, ignored, "{profile:?}: ignored");
    }
}

#[test]
fn the_outline_surrounds_the_glyphs_and_never_covers_a_neighbor() {
    let _gpu = gpu();
    let Some(mut r) = fixture(SimProfile::Native) else {
        return;
    };
    // The fixture's glyphs are 3x6 blocks advancing 4: at x4, 12x24 blocks
    // at x = 100 and 116, 4 px apart.
    let params = TextParams {
        scale: 4.0,
        ..WHITE_TEXT
    };
    let red = Color::rgb(255, 0, 0);
    let fx = TextFx {
        outline: Some(TextOutline {
            width: 6.0,
            color: red,
        }),
        ..TextFx::DEFAULT
    };
    let got = frame(&mut r, |r| {
        r.draw_text_fx(
            font(),
            Vec2::new(100.0, 100.0),
            "AB",
            &params,
            &fx,
            &mut |_| GlyphPose::IDENTITY,
        );
    });
    let w = r.internal_size().0;
    let at = |x, y| {
        let p = px(&got, w, x, y);
        [p[0], p[1], p[2]]
    };
    // The fixture font's texels are white, so each draw shows its tint.
    assert_eq!(at(105, 110), [255, 255, 255]);
    assert_eq!(at(117, 110), [255, 255, 255], "the second glyph is on top");
    // Left, above, below, a corner, and between the two letters.
    for (x, y) in [
        (96, 110),
        (105, 96),
        (105, 127),
        (96, 96),
        (113, 110),
        (133, 127),
    ] {
        assert_eq!(at(x, y), rgb(red), "outline at {x},{y}");
    }
    for (x, y) in [(90, 110), (105, 90), (105, 133), (137, 110)] {
        assert_eq!(at(x, y), rgb(CLEAR), "past the outline at {x},{y}");
    }
}

/// The eight copies of an outline overlap: a fading title must still blend
/// as one, not show its outline through the letters.
#[test]
fn an_outlined_text_fades_as_one() {
    let _gpu = gpu();
    let Some(mut r) = fixture(SimProfile::Native) else {
        return;
    };
    let w = r.internal_size().0;
    let red = Color::rgb(255, 0, 0);
    // (text alpha, outline alpha): 100, 50 and 25 % text, and a translucent
    // outline under an opaque text.
    for (text, outline) in [(255, 255), (128, 255), (64, 255), (255, 128), (128, 128)] {
        let params = TextParams {
            scale: 4.0,
            tint: Color::rgba(255, 255, 255, text),
            ..WHITE_TEXT
        };
        let fx = TextFx {
            outline: Some(TextOutline {
                width: 6.0,
                color: Color::rgba(255, 0, 0, outline),
            }),
            ..TextFx::DEFAULT
        };
        let rim = ((outline as u32 * text as u32 + 127) / 255) as u8;
        let got = frame(&mut r, |r| {
            // What one blend of each color looks like.
            let white = Color::rgba(255, 255, 255, text);
            r.fill_rect(Rect::new(300.0, 300.0, 20.0, 20.0), white);
            r.fill_rect(
                Rect::new(340.0, 300.0, 20.0, 20.0),
                Color::rgba(red.r, red.g, red.b, rim),
            );
            r.draw_text_fx(
                font(),
                Vec2::new(100.0, 100.0),
                "AB",
                &params,
                &fx,
                &mut |_| GlyphPose::IDENTITY,
            );
        });
        let at = |x, y| px(&got, w, x, y);
        let (core, edge) = (at(310, 310), at(350, 310));
        let case = format!("text {text}, outline {outline}");
        // In a glyph, also where its neighbor's outline covers it.
        for x in [105, 111, 117] {
            assert_near(at(x, 110), [core[0], core[1], core[2]], 1, &case);
        }
        // Outline only: a side, a corner, between the letters where both
        // outlines meet, above and below.
        for (x, y) in [(96, 110), (96, 96), (113, 110), (105, 96), (105, 127)] {
            assert_near(at(x, y), [edge[0], edge[1], edge[2]], 1, &case);
        }
        assert_eq!(at(90, 110), at(0, 0), "{case}: past the outline");
        assert_eq!(at(105, 110)[3], 255, "{case}: the picture stays opaque");
    }
    // Under a scissor, over another draw, and in a scene pass with MSAA and
    // a render scale.
    let params = TextParams {
        scale: 16.0,
        tint: Color::rgba(255, 255, 255, 128),
        ..WHITE_TEXT
    };
    let fx = TextFx {
        outline: Some(TextOutline {
            width: 8.0,
            color: red,
        }),
        ..TextFx::DEFAULT
    };
    for (scale, msaa) in [(1.0, false), (0.5, true)] {
        r.set_render_scale(scale);
        r.set_msaa(msaa);
        let got = frame(&mut r, |r| {
            r.fill_rect(Rect::new(0.0, 0.0, 640.0, 480.0), Color::rgb(0, 0, 200));
            r.set_scissor(Some(Rect::new(0.0, 0.0, 200.0, 480.0)));
            r.draw_text_fx(
                font(),
                Vec2::new(100.0, 100.0),
                "AB",
                &params,
                &fx,
                &mut |_| GlyphPose::IDENTITY,
            );
            r.set_scissor(None);
            r.set_camera(&Camera3::DEFAULT);
        });
        let at = |x, y| px(&got, w, x, y);
        assert_near(at(124, 150), [128, 128, 228], 2, "half white on blue");
        assert_near(at(95, 150), [128, 0, 100], 2, "half red on blue");
        assert_near(at(210, 150), [0, 0, 200], 2, "scissored");
    }
}

/// Flat triangles flash like `fill_rect`, by what shows of them.
#[test]
fn the_flash_monitor_watches_flat_triangles() {
    let _gpu = gpu();
    let Some(mut r) = fixture(SimProfile::Native) else {
        return;
    };
    let strobe = |r: &mut PcRenderer, rect: Rect, clip: Option<Rect>| {
        let before = r.flash_strobes();
        for i in 0..40 {
            frame(r, |r| {
                if i % 2 == 0 {
                    r.set_scissor(clip);
                    r.draw_triangles_2d(None, &corners(rect, Color::WHITE));
                }
            });
        }
        r.flash_strobes() - before
    };
    let screen = Rect::new(0.0, 0.0, 640.0, 480.0);
    let small = Rect::new(0.0, 0.0, 100.0, 100.0);
    assert_eq!(strobe(&mut r, small, None), 0, "a small shape");
    assert_eq!(strobe(&mut r, screen, Some(small)), 0, "cut to a small one");
    assert_eq!(strobe(&mut r, screen, None), 1, "the screen");
}

#[test]
fn a_quarter_turn_moves_every_lit_pixel_with_it() {
    let _gpu = gpu();
    let Some(mut r) = fixture(SimProfile::Native) else {
        return;
    };
    let params = TextParams {
        scale: 5.0,
        tint: Color::WHITE,
        align: TextAlign::Right,
    };
    // The pivot: pos + origin.
    let (pos, origin) = (Vec2::new(300.0, 200.0), Vec2::new(20.0, 40.0));
    let (cx, cy) = (320u32, 240u32);
    let flat = frame(&mut r, |r| r.draw_text(font(), pos, "AB?\nA", &params));
    let fx = TextFx {
        rotation: core::f32::consts::FRAC_PI_2,
        origin,
        ..TextFx::DEFAULT
    };
    let turned = frame(&mut r, |r| {
        r.draw_text_fx(font(), pos, "AB?\nA", &params, &fx, &mut |_| {
            GlyphPose::IDENTITY
        })
    });
    let (w, h) = r.internal_size();
    let mut lit = 0;
    for y in 0..h {
        for x in 0..w {
            let p = px(&flat, w, x, y);
            if p == px(&flat, w, 0, 0) {
                continue;
            }
            lit += 1;
            // Pixel centers turned a quarter clockwise about (cx, cy).
            let (tx, ty) = (cx + cy - y - 1, cy + x - cx);
            assert_eq!(px(&turned, w, tx, ty), p, "{x},{y} -> {tx},{ty}");
        }
    }
    assert_eq!(lit, 4 * 15 * 30, "four 15x30 blocks");
    assert!(differing(&flat, &turned, 0) > 0);
}

/// Every kind of 2D draw, all of them crossing the middle of the frame.
fn everything_2d(r: &mut PcRenderer) {
    for i in 0..5 {
        let at = Vec2::new(60.0 + 110.0 * i as f32, 60.0 + 70.0 * i as f32);
        r.draw_sprite(
            sprite(SPLIT),
            at,
            &SpriteParams {
                scale: Vec2::new(12.0, 12.0),
                rotation: 0.3 * i as f32,
                ..SpriteParams::DEFAULT
            },
        );
    }
    r.fill_rect(
        Rect::new(40.0, 200.0, 560.0, 40.0),
        Color::rgba(255, 255, 255, 100),
    );
    let params = TextParams {
        scale: 10.0,
        tint: Color::rgb(255, 0, 255),
        align: TextAlign::Center,
    };
    r.draw_text(font(), Vec2::new(320.0, 50.0), "AB?BAAB?", &params);
    let fx = TextFx {
        rotation: 0.4,
        outline: Some(TextOutline {
            width: 5.0,
            color: Color::WHITE,
        }),
        ..TextFx::DEFAULT
    };
    r.draw_text_fx(
        font(),
        Vec2::new(320.0, 250.0),
        "BABABABA",
        &params,
        &fx,
        &mut |g| tilt(g),
    );
    let v = |x, y, c| Vertex2d::new(Vec2::new(x, y), c);
    r.draw_triangles_2d(
        None,
        &[
            v(20.0, 460.0, Color::rgb(255, 0, 0)),
            v(320.0, 20.0, Color::rgb(0, 255, 0)),
            v(620.0, 400.0, Color::rgba(0, 0, 255, 128)),
        ],
    );
    let t = |x, y, u, v| Vertex2d::textured(Vec2::new(x, y), Vec2::new(u, v), Color::WHITE);
    r.draw_triangles_2d(
        Some(sprite(SPLIT)),
        &[
            t(90.0, 90.0, 0.0, 0.0),
            t(250.0, 100.0, 8.0, 0.0),
            t(120.0, 300.0, 0.0, 8.0),
        ],
    );
}

/// What this adapter's rasterizer paints past a scissor in a 4x MSAA pass,
/// in plain wgpu, no engine code: the adapter's name and whether one pixel
/// past the left edge and past the top edge is painted. A conformant
/// rasterizer paints none. Only those two sides are looked at, and only one
/// pixel: anything else is for the assertions to fail on.
fn scissor_leak() -> (String, bool, bool) {
    const SIDE: u32 = 256;
    // Not a multiple of 64 (a software rasterizer's tile).
    const AT: u32 = 100;
    const SHADER: &str = r"
        @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
            let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
            return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
        }
        @fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }
    ";
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let name = adapter.get_info().name;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(format.into())],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: 4,
            ..Default::default()
        },
        multiview_mask: None,
        cache: None,
    });
    let texture = |sample_count, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: SIDE,
                height: SIDE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let samples = texture(4, wgpu::TextureUsages::RENDER_ATTACHMENT);
    let resolved = texture(
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(SIDE * SIDE * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let samples = samples.create_view(&Default::default());
        let resolve = resolved.create_view(&Default::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &samples,
                resolve_target: Some(&resolve),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&pipeline);
        pass.set_scissor_rect(AT, AT, 64, 64);
        pass.draw(0..3, 0..1);
    }
    encoder.copy_texture_to_buffer(
        resolved.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIDE * 4),
                rows_per_image: None,
            },
        },
        resolved.size(),
    );
    queue.submit([encoder.finish()]);
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = buffer.slice(..).get_mapped_range();
    let painted = |x: u32, y: u32| data[((y * SIDE + x) * 4 + 3) as usize] > 0;
    let mid = AT + 32;
    assert!(painted(AT, mid) && painted(mid, AT), "the probe drew");
    let left = painted(AT - 1, mid) && !painted(AT - 2, mid);
    let top = painted(mid, AT - 1) && !painted(mid, AT - 2);
    (name, left, top)
}

/// Inside `rect` the frame is `full`'s, outside it `bare`'s exactly.
/// Inside, a gradient may round one step differently under a scissor.
/// `margin` pixels around the edge are not checked (a scaled scene is
/// upscaled with a filter), nor `leak.x` more outside its left edge and
/// `leak.y` more above its top one (a driver's rasterizer, `scissor_leak`).
#[track_caller]
fn assert_clipped(
    got: &[u8],
    full: &[u8],
    bare: &[u8],
    w: u32,
    rect: Rect,
    margin: f32,
    leak: Vec2,
) {
    let mut outside_drawn = 0;
    for (i, p) in got.as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = ((i as u32 % w) as f32 + 0.5, (i as u32 / w) as f32 + 0.5);
        let (right, bottom) = (x - rect.pos.x - rect.size.x, y - rect.pos.y - rect.size.y);
        let distance = (rect.pos.x - x).max(rect.pos.y - y).max(right).max(bottom);
        let grown = (rect.pos.x - leak.x - x)
            .max(rect.pos.y - leak.y - y)
            .max(right)
            .max(bottom);
        if distance.abs() < margin || (distance > 0.0 && grown < margin) {
            continue;
        }
        let (want, slack) = if distance < 0.0 { (full, 1) } else { (bare, 0) };
        let want = &want[i * 4..i * 4 + 4];
        assert!(
            p.iter().zip(want).all(|(a, b)| a.abs_diff(*b) <= slack),
            "at {x},{y}: {p:?}, want {want:?}"
        );
        outside_drawn += usize::from(full[i * 4..i * 4 + 4] != bare[i * 4..i * 4 + 4]);
    }
    assert!(outside_drawn > 0, "the draws are there to clip");
}

#[test]
fn nothing_is_drawn_outside_the_scissor() {
    let _gpu = gpu();
    let Some(mut r) = fixture(SimProfile::Native) else {
        return;
    };
    let w = r.internal_size().0;
    let bare = frame(&mut r, |_| {});
    let full = frame(&mut r, everything_2d);
    let rect = Rect::new(101.0, 77.0, 260.0, 190.0);
    let under = |r: &mut PcRenderer, clip| {
        frame(r, |r| {
            r.set_scissor(Some(clip));
            assert!(r.scissor().is_some());
            everything_2d(r);
        })
    };
    r.set_scissor(Some(rect));
    assert_eq!(r.scissor(), Some(rect));
    let got = under(&mut r, rect);
    assert_clipped(&got, &full, &bare, w, rect, 0.0, Vec2::ZERO);
    // Partly off the screen.
    let corner = Rect::new(-50.0, -50.0, 250.0, 200.0);
    let got = under(&mut r, corner);
    assert_clipped(&got, &full, &bare, w, corner, 0.0, Vec2::ZERO);
    // No area, inside out or off the screen: nothing at all.
    for clip in [
        Rect::new(100.0, 100.0, 0.0, 50.0),
        Rect::new(100.0, 100.0, -20.0, 50.0),
        Rect::new(700.0, 10.0, 50.0, 50.0),
        Rect::new(-100.0, -100.0, 100.0, 100.0),
        Rect::new(f32::NAN, 0.0, 50.0, 50.0),
    ] {
        assert!(under(&mut r, clip) == bare, "{clip:?}");
    }
    // `begin_frame` lifts it, and so does `None`.
    r.set_scissor(Some(rect));
    assert!(frame(&mut r, everything_2d) == full);
    let lifted = frame(&mut r, |r| {
        r.set_scissor(Some(Rect::new(0.0, 0.0, 0.0, 0.0)));
        everything_2d(r);
        r.set_scissor(None);
        r.fill_rect(Rect::new(0.0, 0.0, 30.0, 30.0), Color::WHITE);
    });
    assert_eq!(&lifted[..3], &[255, 255, 255]);
}

#[test]
fn nested_scissors_intersect_and_restore() {
    let _gpu = gpu();
    let Some(mut r) = fixture(SimProfile::Native) else {
        return;
    };
    let w = r.internal_size().0;
    let outer = Rect::new(100.0, 100.0, 200.0, 200.0);
    let inner = Rect::new(250.0, 50.0, 200.0, 100.0);
    let all = Rect::new(0.0, 0.0, 640.0, 480.0);
    let got = frame(&mut r, |r| {
        r.set_scissor(Some(outer));
        let was = r.scissor();
        r.set_scissor(was.map(|o| o.intersection(&inner)));
        r.fill_rect(all, Color::rgb(255, 0, 0));
        r.set_scissor(was);
        r.fill_rect(Rect::new(0.0, 250.0, 640.0, 10.0), Color::rgb(0, 255, 0));
    });
    let at = |x, y| {
        let p = px(&got, w, x, y);
        [p[0], p[1], p[2]]
    };
    assert_eq!(at(260, 120), [255, 0, 0], "in both");
    assert_eq!(at(240, 120), rgb(CLEAR), "outer only");
    assert_eq!(at(320, 120), rgb(CLEAR), "inner only");
    assert_eq!(at(120, 255), [0, 255, 0], "the outer one is back");
    assert_eq!(at(320, 255), rgb(CLEAR));
}

/// 2D before the last 3D draw lands in the scaled, multisampled scene pass
/// and 2D after it on the picture: the scissor, in screen pixels, holds in
/// both, and the 3D is not clipped.
#[test]
fn the_scissor_holds_under_a_render_scale_and_msaa() {
    let _gpu = gpu();
    let Some(mut r) = fixture(SimProfile::Native) else {
        return;
    };
    let ball = |r: &mut PcRenderer| {
        r.set_camera(&Camera3 {
            eye: Vec3::new(0.0, 0.0, -6.0),
            target: Vec3::ZERO,
            ..Camera3::DEFAULT
        });
        r.set_light(&DEFAULT_LIGHT);
        r.draw_model(
            model(BALL),
            &Transform3::default(),
            Material::VertexLit,
            &ModelParams::DEFAULT,
        );
    };
    // Some rasterizers paint past a scissor in a multisampled pass: measured
    // here, without the engine, and allowed only where found, only with MSAA.
    let (adapter, left, top) = scissor_leak();
    assert!(r.adapter_info().starts_with(&adapter), "the same adapter");
    // Not `eprintln!`: the test harness holds that back when a test passes,
    // and the log of a run must say when the allowance was used.
    let _ = writeln!(
        std::io::stderr(),
        "scissor probe (4x MSAA, plain wgpu) on {}: one pixel painted past the left edge: \
         {left}, past the top edge: {top}",
        r.adapter_info()
    );
    for (scale, msaa) in [(1.0, false), (0.5, false), (0.5, true), (1.0, true)] {
        r.set_render_scale(scale);
        r.set_msaa(msaa);
        let w = r.internal_size().0;
        let rect = Rect::new(120.0, 100.0, 240.0, 180.0);
        // The upscale is bilinear. At scale 0.5 a scene pixel is 2 picture
        // pixels, so the picture's pixel centers 0.5 px from an edge blend the
        // scene pixels on both sides of it, and those 1.5 px away only their
        // own side's: a margin of 1 px (0.5 / scale). None unscaled.
        let margin = if scale < 1.0 { 0.5 / scale } else { 0.0 };
        // The driver's one scene pixel, in picture pixels, on the sides it
        // showed.
        let past = |leaks: bool| if msaa && leaks { 1.0 / scale } else { 0.0 };
        let leak = Vec2::new(past(left), past(top));
        for before in [true, false] {
            let draws = |r: &mut PcRenderer, clip: Option<Rect>, two_d: bool| {
                frame(r, |r| {
                    let flat = |r: &mut PcRenderer| {
                        if two_d {
                            r.set_scissor(clip);
                            everything_2d(r);
                            r.set_scissor(None);
                        }
                    };
                    if before {
                        flat(r);
                        ball(r);
                    } else {
                        ball(r);
                        flat(r);
                    }
                })
            };
            let bare = draws(&mut r, None, false);
            let full = draws(&mut r, None, true);
            let got = draws(&mut r, Some(rect), true);
            assert_clipped(&got, &full, &bare, w, rect, margin, leak);
        }
    }
}

#[test]
fn a_render_target_has_its_own_scissor() {
    let _gpu = gpu();
    let Some(mut r) = fixture(SimProfile::Native) else {
        return;
    };
    let target = RenderTarget::new("targets/clip", 64, 32);
    let w = r.internal_size().0;
    let got = frame(&mut r, |r| {
        r.set_scissor(Some(Rect::new(0.0, 0.0, 1.0, 1.0)));
        assert!(r.begin_target(&target, Color::rgb(0, 0, 255)));
        assert_eq!(r.scissor(), None, "a target starts unclipped");
        r.set_scissor(Some(Rect::new(8.0, 8.0, 16.0, 16.0)));
        r.fill_rect(Rect::new(0.0, 0.0, 64.0, 32.0), Color::rgb(255, 0, 0));
        r.end_target();
        assert_eq!(r.scissor(), None, "and leaves none behind");
        r.draw_sprite(target.sprite, Vec2::ZERO, &SpriteParams::DEFAULT);
    });
    let at = |x, y| {
        let p = px(&got, w, x, y);
        [p[0], p[1], p[2]]
    };
    assert_eq!(at(10, 10), [255, 0, 0]);
    assert_eq!(at(4, 4), [0, 0, 255]);
    assert_eq!(at(30, 10), [0, 0, 255]);
}

#[test]
fn triangles_draw_in_either_winding_in_paint_order_with_color_and_texture() {
    let _gpu = gpu();
    let Some(mut r) = fixture(SimProfile::Native) else {
        return;
    };
    let w = r.internal_size().0;
    let red = Color::rgb(255, 0, 0);
    let v = |x, y| Vertex2d::new(Vec2::new(x, y), red);
    let got = frame(&mut r, |r| {
        // Clockwise, then counter-clockwise.
        r.draw_triangles_2d(None, &[v(10.0, 10.0), v(90.0, 10.0), v(10.0, 90.0)]);
        r.draw_triangles_2d(None, &[v(110.0, 10.0), v(110.0, 90.0), v(190.0, 10.0)]);
        // Under a rectangle drawn after it, over one drawn before it.
        r.fill_rect(Rect::new(200.0, 10.0, 80.0, 80.0), Color::rgb(0, 255, 0));
        r.draw_triangles_2d(None, &corners(Rect::new(220.0, 30.0, 40.0, 40.0), red));
        r.fill_rect(Rect::new(230.0, 40.0, 20.0, 20.0), Color::rgb(0, 0, 255));
        // Color per vertex: black on the left to white on the right.
        let ramp = corners(Rect::new(10.0, 200.0, 256.0, 40.0), Color::BLACK).map(|c| Vertex2d {
            color: if c.pos.x > 100.0 {
                Color::WHITE
            } else {
                c.color
            },
            ..c
        });
        r.draw_triangles_2d(None, &ramp);
        // The split sprite (green | blue), stretched over a quad.
        let quad = corners(Rect::new(300.0, 10.0, 80.0, 80.0), Color::WHITE).map(|c| Vertex2d {
            uv: Vec2::new((c.pos.x - 300.0) / 10.0, (c.pos.y - 10.0) / 10.0),
            ..c
        });
        r.draw_triangles_2d(Some(sprite(SPLIT)), &quad);
        // Two corners left over, and an unknown texture: nothing.
        r.draw_triangles_2d(None, &[v(400.0, 10.0), v(480.0, 10.0)]);
        r.draw_triangles_2d(
            Some(trino_core::SpriteId(0xDEAD)),
            &corners(Rect::new(400.0, 10.0, 80.0, 80.0), red),
        );
    });
    let at = |x, y| {
        let p = px(&got, w, x, y);
        [p[0], p[1], p[2]]
    };
    assert_eq!(at(20, 20), [255, 0, 0], "clockwise");
    assert_eq!(at(120, 20), [255, 0, 0], "counter-clockwise");
    assert_eq!(at(80, 80), rgb(CLEAR), "past the long edge");
    assert_eq!(at(210, 20), [0, 255, 0]);
    assert_eq!(at(225, 35), [255, 0, 0]);
    assert_eq!(at(240, 50), [0, 0, 255]);
    for x in [20u32, 74, 138, 202, 258] {
        let want = (x - 10) as u8;
        assert_near(px(&got, w, x, 220), [want; 3], 2, "ramp");
    }
    assert_eq!(at(320, 50), [0, 255, 0], "left texels");
    assert_eq!(at(360, 50), [0, 0, 255], "right texels");
    assert_eq!(at(440, 50), rgb(CLEAR));
    let s = r.stats();
    assert_eq!((s.sprites, s.not_loaded), (7, 1), "{s:?}");
}

/// Stereo records and replays the frame's calls on the 3DS profile, which
/// has no scissor, glyph effects or triangles: the recording is as before.
#[test]
fn a_stereo_recording_is_untouched_by_the_calls_the_profile_ignores() {
    let _gpu = gpu();
    let Some(mut r) = fixture(SimProfile::N3ds) else {
        return;
    };
    r.set_stereo_view(StereoView::Anaglyph);
    let settings = StereoSettings::new(0.2, 4.0).with_slider(1.0);
    let params = TextParams {
        scale: 4.0,
        ..WHITE_TEXT
    };
    let at = Vec2::new(40.0, 40.0);
    let plain = frame(&mut r, |r| {
        r.set_stereo(Some(&settings));
        r.set_layer_depth(trino_core::LayerDepth(6));
        r.draw_text(font(), at, "AB?", &params);
    });
    let stats = r.stats().stereo;
    assert_eq!(stats.eyes, 2);
    let with = frame(&mut r, |r| {
        r.set_stereo(Some(&settings));
        r.set_layer_depth(trino_core::LayerDepth(6));
        r.set_scissor(Some(Rect::new(0.0, 0.0, 1.0, 1.0)));
        let fx = TextFx {
            rotation: 1.0,
            ..TextFx::DEFAULT
        };
        r.draw_text_fx(font(), at, "AB?", &params, &fx, &mut |g| tilt(g));
        r.draw_triangles_2d(
            None,
            &corners(Rect::new(0.0, 0.0, 99.0, 99.0), Color::WHITE),
        );
    });
    assert!(plain == with);
    assert_eq!(r.stats().stereo, stats);
}
