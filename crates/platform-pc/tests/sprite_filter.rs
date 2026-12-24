//! `SpriteParams::filter` on the PC renderer (issue #249, ADR 0070): a
//! turned card's edge has steps in between with `Bilinear` and none without,
//! a region never shows its neighbors in the atlas, `Default` and `Point`
//! are the draw there always was, and draws keep their order whatever they
//! filter with. One golden (`tests/golden/pc/sprite_filter.png`, `cargo
//! xtask test --bless`).
//!
//! GPU-gated like the goldens: no adapter = skip, unless
//! `TRINO_REQUIRE_GPU` is set.

mod common;

use std::path::PathBuf;

use common::*;
use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
use trino_core::{
    Color, DynVertex, DynamicMesh, Mat34, ModelParams, Rect, RenderTarget, Renderer, SpriteId,
    SpriteParams, TexFilter, Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const ATLAS: SpriteId = SpriteId(0x2490);
const OTHER: SpriteId = SpriteId(0x2491);
/// The atlas is `SIDE` texels a side.
const SIDE: u32 = 32;
/// A white 14×10 card with a ring of transparent white texels around it.
const CARD: Rect = Rect::new(0.0, 0.0, 16.0, 12.0);
/// Red and blue columns by turns, opaque, green on all four sides.
const STRIPES: Rect = Rect::new(18.0, 2.0, 8.0, 8.0);
/// One red texel in the green.
const DOT: Rect = Rect::new(20.0, 20.0, 1.0, 1.0);

/// One GPU test at a time in this binary (see `local_lights.rs`).
static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn gpu() -> std::sync::MutexGuard<'static, ()> {
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn inside(r: Rect, x: u32, y: u32) -> bool {
    let (x, y) = (x as f32, y as f32);
    x >= r.pos.x && x < r.pos.x + r.size.x && y >= r.pos.y && y < r.pos.y + r.size.y
}

fn texel(x: u32, y: u32) -> [u8; 4] {
    if inside(CARD, x, y) {
        let solid = (1..15).contains(&x) && (1..11).contains(&y);
        [255, 255, 255, if solid { 255 } else { 0 }]
    } else if inside(STRIPES, x, y) {
        if x % 2 == 0 {
            [255, 0, 0, 255]
        } else {
            [0, 0, 255, 255]
        }
    } else if inside(DOT, x, y) {
        [255, 0, 0, 255]
    } else {
        [0, 255, 0, 255]
    }
}

fn atlas() -> Vec<u8> {
    (0..SIDE * SIDE)
        .flat_map(|i| texel(i % SIDE, i / SIDE))
        .collect()
}

fn renderer(profile: SimProfile) -> Option<PcRenderer> {
    let mut r = headless(profile)?;
    r.upload_sprite(ATLAS, SIDE, SIDE, &atlas());
    r.upload_sprite(OTHER, 4, 4, &solid(4, 4, [255, 255, 0, 255]));
    Some(r)
}

fn frame(r: &mut PcRenderer, draw: impl FnOnce(&mut PcRenderer)) -> Vec<u8> {
    r.begin_frame(Color::BLACK);
    draw(r);
    r.end_frame();
    r.read_offscreen()
}

fn of(region: Rect, scale: f32, rotation: f32, filter: TexFilter) -> SpriteParams {
    SpriteParams {
        region: Some(region),
        scale: Vec2::new(scale, scale),
        rotation,
        filter,
        ..SpriteParams::DEFAULT
    }
}

#[test]
fn a_turned_cards_edge_has_steps_in_between_only_with_bilinear() {
    let _g = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let (w, h) = r.internal_size();
    let mut shot = |filter| {
        let p = of(CARD, 12.0, 0.07, filter);
        frame(&mut r, |r| r.draw_sprite(ATLAS, Vec2::new(60.0, 60.0), &p))
    };
    let (near, smooth) = (shot(TexFilter::Default), shot(TexFilter::Bilinear));
    let between = |f: &[u8]| {
        f.as_chunks::<4>()
            .0
            .iter()
            .filter(|p| (8..248).contains(&p[0]))
            .count()
    };
    assert_eq!(
        between(&near),
        0,
        "nearest: black or white, nothing between"
    );
    assert!(between(&smooth) > 1000, "{}", between(&smooth));
    // Where the left edge crosses each row, by the light in the row's left
    // half: nearest moves it in whole pixels, bilinear by the slope.
    let steps = |f: &[u8]| {
        let edge = |y: u32| {
            let light: u32 = (0..150).map(|x| u32::from(px(f, w, x, y)[0])).sum();
            150.0 - light as f32 / 255.0
        };
        assert!(h > 180);
        (100..160)
            .map(|y| (edge(y) - edge(y + 1)).abs())
            .fold(0.0f32, f32::max)
    };
    assert_eq!(steps(&near), 1.0);
    assert!(steps(&smooth) < 0.15, "{}", steps(&smooth));
}

/// A small black 3D quad in the middle of the screen.
fn speck(r: &mut PcRenderer) {
    let n = Vec3::new(0.0, 0.0, -1.0);
    let quad = [(-0.1, -0.1), (0.1, -0.1), (0.1, 0.1), (-0.1, 0.1)]
        .map(|(x, y)| DynVertex::new(Vec3::new(x, y, 0.0), n, Color::BLACK));
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 0.0, -9.0),
        target: Vec3::ZERO,
        ..Camera3::DEFAULT
    });
    r.set_light(&DEFAULT_LIGHT);
    r.draw_mesh(
        &DynamicMesh::new(&quad, &[0, 2, 1, 0, 3, 2]),
        &Mat34::IDENTITY,
        &ModelParams {
            double_sided: true,
            ..ModelParams::DEFAULT
        },
    );
}

#[test]
fn a_region_shows_none_of_its_neighbors() {
    let _g = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    // The only green is outside the regions: none may show, turned, flipped,
    // enlarged, reduced or under MSAA (which shades pixels whose center is
    // outside the quad).
    for msaa in [false, true] {
        r.set_msaa(msaa);
        for region in [STRIPES, DOT] {
            for scale in [0.6, 1.0, 1.37, 7.3, 40.0] {
                for (turn, flip) in [(0.0, false), (0.3, false), (0.3, true), (2.0, true)] {
                    let p = SpriteParams {
                        flip_x: flip,
                        flip_y: flip,
                        ..of(region, scale, turn, TexFilter::Bilinear)
                    };
                    let f = frame(&mut r, |r| {
                        r.draw_sprite(ATLAS, Vec2::new(80.3, 90.7), &p);
                        // What is drawn before the last 3D draw is
                        // multisampled with it.
                        speck(r);
                    });
                    assert!(r.stats().dynamic_meshes == 1);
                    let green = f.as_chunks::<4>().0.iter().map(|p| p[1]).max();
                    assert_eq!(
                        green,
                        Some(0),
                        "msaa {msaa} {region:?} x{scale} turned {turn} flip {flip}"
                    );
                    // (MSAA mixes the outline's pixels with what is behind.)
                    if region == DOT && scale > 1.0 && !msaa {
                        let seen = f.as_chunks::<4>().0.iter().filter(|p| p[0] > 0);
                        assert!(seen.clone().count() > 0);
                        assert!(
                            { seen }.all(|p| p[0] == 255),
                            "a one-texel region is one color"
                        );
                    }
                }
            }
        }
    }
}

/// What a bilinear read of `region` gives at `t` (0..1 across it), worked
/// out here: the coordinate held half a texel inside, four texels weighed.
fn reference(region: Rect, t: Vec2) -> [f32; 3] {
    let at = |t: f32, from: f32, size: f32| (from + t * size).clamp(from + 0.5, from + size - 0.5);
    let u = at(t.x, region.pos.x, region.size.x) - 0.5;
    let v = at(t.y, region.pos.y, region.size.y) - 0.5;
    let (x, y) = (u.floor(), v.floor());
    let (fx, fy) = (u - x, v - y);
    let get = |dx: u32, dy: u32| texel(x as u32 + dx, y as u32 + dy);
    std::array::from_fn(|c| {
        let g = |dx, dy| f32::from(get(dx, dy)[c]);
        (g(0, 0) * (1.0 - fx) + g(1, 0) * fx) * (1.0 - fy)
            + (g(0, 1) * (1.0 - fx) + g(1, 1) * fx) * fy
    })
}

#[test]
fn the_reads_match_the_reference_flipped_or_not() {
    let _g = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let w = r.internal_size().0;
    let whole = Rect::new(0.0, 0.0, SIDE as f32, SIDE as f32);
    for region in [Some(STRIPES), None] {
        for (flip_x, flip_y) in [(false, false), (true, false), (false, true)] {
            let p = SpriteParams {
                region,
                flip_x,
                flip_y,
                scale: Vec2::new(9.0, 7.0),
                filter: TexFilter::Bilinear,
                ..SpriteParams::DEFAULT
            };
            let f = frame(&mut r, |r| r.draw_sprite(ATLAS, Vec2::new(20.0, 10.0), &p));
            let area = region.unwrap_or(whole);
            let (dw, dh) = (area.size.x * 9.0, area.size.y * 7.0);
            for y in 0..dh as u32 {
                for x in 0..dw as u32 {
                    let mut t = Vec2::new((x as f32 + 0.5) / dw, (y as f32 + 0.5) / dh);
                    if flip_x {
                        t.x = 1.0 - t.x;
                    }
                    if flip_y {
                        t.y = 1.0 - t.y;
                    }
                    if region.is_none() && inside(CARD, (t.x * 32.0) as u32, (t.y * 32.0) as u32)
                        || region.is_none() && t.x < 0.55 && t.y < 0.42
                    {
                        // The card blends by its alpha: not this reference.
                        continue;
                    }
                    let (got, want) = (px(&f, w, 20 + x, 10 + y), reference(area, t));
                    for c in 0..3 {
                        // A GPU weighs texels in steps of 1/256.
                        assert!(
                            (f32::from(got[c]) - want[c]).abs() <= 2.5,
                            "{region:?} flip {flip_x} {flip_y} at {x},{y}: {got:?} for {want:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn filters_keep_the_paint_order_and_cost_a_draw_call_per_change() {
    let _g = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let w = r.internal_size().0;
    let calls = |r: &mut PcRenderer, filters: &[TexFilter]| {
        let f = frame(r, |r| {
            for (i, &filter) in filters.iter().enumerate() {
                // Each covers the middle of the one before.
                let p = SpriteParams {
                    tint: Color::rgb(40 * (i as u8 + 1), 0, 0),
                    ..of(DOT, 40.0, 0.0, filter)
                };
                r.draw_sprite(ATLAS, Vec2::new(20.0 + 10.0 * i as f32, 20.0), &p);
            }
        });
        for i in 0..filters.len() as u32 {
            let got = px(&f, w, 25 + 10 * i, 40)[0];
            assert_eq!(u32::from(got), 40 * (i + 1), "{filters:?}: draw {i}");
        }
        r.frame_times().draw_calls
    };
    use TexFilter::{Bilinear as B, Default as D, Point as P};
    let one = calls(&mut r, &[D, D, D, D]);
    assert_eq!(calls(&mut r, &[B, B, B, B]), one);
    assert_eq!(calls(&mut r, &[D, P, D, P]), one, "Point is Default here");
    assert_eq!(calls(&mut r, &[D, D, B, B]), one + 1);
    assert_eq!(calls(&mut r, &[D, B, D, B]), one + 3);
}

#[test]
fn default_and_point_are_the_same_draw_and_the_console_profiles_ignore_the_filter() {
    let _g = gpu();
    for profile in [
        SimProfile::Native,
        SimProfile::Web,
        SimProfile::N64,
        SimProfile::N3ds,
    ] {
        let Some(mut r) = renderer(profile) else {
            return;
        };
        let smooths = matches!(profile, SimProfile::Native | SimProfile::Web);
        assert_eq!(r.caps().sprite_filter, smooths);
        let mut shot = |filter| {
            let p = of(CARD, 5.3, 0.2, filter);
            let f = frame(&mut r, |r| r.draw_sprite(ATLAS, Vec2::new(40.0, 40.0), &p));
            (f, r.frame_times().draw_calls)
        };
        let default = shot(TexFilter::Default);
        assert!(shot(TexFilter::Point) == default, "{profile:?}");
        let bilinear = shot(TexFilter::Bilinear);
        assert_eq!(bilinear != default, smooths, "{profile:?}");
        // The renderer-wide filter is the 3D draws'.
        r.set_texture_filter(TexFilter::Bilinear);
        let p = of(CARD, 5.3, 0.2, TexFilter::Default);
        let f = frame(&mut r, |r| r.draw_sprite(ATLAS, Vec2::new(40.0, 40.0), &p));
        assert!(
            f == default.0,
            "{profile:?}: set_texture_filter moved a sprite"
        );
    }
}

/// The N64 look reads a sprite its own way, so the renderer says that it
/// can't filter one while the look is on.
#[test]
fn the_n64_look_takes_the_filter_away_and_gives_it_back() {
    let _g = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let mut shot = |on: bool, filter| {
        r.set_n64_look(on);
        assert_eq!(r.caps().sprite_filter, !on);
        let p = of(CARD, 5.3, 0.2, filter);
        frame(&mut r, |r| r.draw_sprite(ATLAS, Vec2::new(40.0, 40.0), &p))
    };
    for on in [false, true, false] {
        let same = shot(on, TexFilter::Bilinear) == shot(on, TexFilter::Default);
        assert_eq!(same, on);
    }
}

#[test]
fn a_mipmapped_texture_is_read_at_its_full_size() {
    let _g = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    // Level 1 up would mix the stripes with the green around them.
    r.upload_sprite_mipmapped(OTHER, SIDE, SIDE, &atlas());
    assert!(r.samples_mipmaps() && r.sprite_levels(OTHER) > 1);
    let p = of(STRIPES, 0.3, 0.2, TexFilter::Bilinear);
    let mut shot = |id| frame(&mut r, |r| r.draw_sprite(id, Vec2::new(40.0, 40.0), &p));
    assert!(shot(OTHER) == shot(ATLAS));
}

#[test]
fn a_replaced_texture_and_a_render_target_are_read_bilinear_too() {
    let _g = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let w = r.internal_size().0;
    let p = SpriteParams {
        scale: Vec2::new(10.0, 10.0),
        filter: TexFilter::Bilinear,
        ..SpriteParams::DEFAULT
    };
    let at = Vec2::new(10.0, 10.0);
    let f = frame(&mut r, |r| r.draw_sprite(OTHER, at, &p));
    assert_eq!(px(&f, w, 30, 30), [255, 255, 0, 255]);
    r.upload_sprite(OTHER, 4, 4, &solid(4, 4, [0, 0, 255, 255]));
    let f = frame(&mut r, |r| r.draw_sprite(OTHER, at, &p));
    assert_eq!(px(&f, w, 30, 30), [0, 0, 255, 255], "the old texture shows");

    // Half red, half blue, as wide as asked: drawn as a sprite, and with a
    // bilinear sprite drawn into it.
    for size in [8u16, 16] {
        let t = RenderTarget::new("targets/sprite-filter", size, 8);
        let half = f32::from(size) / 2.0;
        let f = frame(&mut r, |r| {
            assert!(r.begin_target(&t, Color::rgb(0, 0, 255)));
            r.fill_rect(Rect::new(0.0, 0.0, half, 8.0), Color::rgb(255, 0, 0));
            r.end_target();
            r.draw_sprite(t.sprite, at, &p);
        });
        let seam = 10 + 5 * u32::from(size);
        // Half a pixel past the seam: 0.05 texel, so 45% red, 55% blue.
        let mix = px(&f, w, seam, 40);
        assert!(
            mix[0].abs_diff(115) < 3 && mix[2].abs_diff(140) < 3,
            "{mix:?}"
        );
        assert_eq!(px(&f, w, seam - 8, 40)[2], 0);
    }
}

#[test]
fn cards_match_their_golden() {
    let _g = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    // Nearest above, bilinear below: a turned card, its stripes, one texel.
    let f = frame(&mut r, |r| {
        r.fill_rect(Rect::new(0.0, 0.0, 640.0, 480.0), Color::rgb(24, 26, 40));
        for (y, filter) in [(40.0, TexFilter::Default), (260.0, TexFilter::Bilinear)] {
            r.draw_sprite(ATLAS, Vec2::new(40.0, y), &of(CARD, 14.0, 0.07, filter));
            r.draw_sprite(ATLAS, Vec2::new(320.0, y), &of(STRIPES, 18.0, 0.07, filter));
            r.draw_sprite(ATLAS, Vec2::new(520.0, y), &of(DOT, 60.0, 0.07, filter));
        }
    });
    let (w, h) = r.internal_size();
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/golden/pc")
        .join("sprite_filter.png");
    if std::env::var("TRINO_BLESS").is_ok() {
        write_png(&path, w, h, &f);
        return;
    }
    let file = std::fs::File::open(&path)
        .unwrap_or_else(|e| panic!("{}: {e} (cargo xtask test --bless)", path.display()));
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .unwrap();
    let mut want = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut want).unwrap();
    assert_eq!((info.width, info.height), (w, h));
    // A quad's turned edge lands on either side by the driver's rounding.
    let far = f
        .as_chunks::<4>()
        .0
        .iter()
        .zip(want.as_chunks::<4>().0)
        .filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 3))
        .count();
    if far * 200 > (w * h) as usize {
        let actual = path.with_file_name("actual").join("sprite_filter.png");
        write_png(&actual, w, h, &f);
        panic!(
            "{far} pixels differ from the golden; see {}",
            actual.display()
        );
    }
}
