//! Texel density (issue #363): the numbers `model inspect` reports and the
//! `density` view of #362 paints.

// The core's square root is a fast one (about 5 parts in a million).
use trino_core::math::{Vec2, Vec3};
use trino_core::texel_density::{
    VIEW_ON_TARGET, VIEW_OVER, VIEW_UNDER, Verdict, triangle, verdict, view_color,
};

/// A right triangle of `m` meters a side whose UVs go `u` by `v` repeats.
fn tri(m: f32, u: f32, v: f32) -> ([Vec3; 3], [Vec2; 3]) {
    (
        [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(m, 0.0, 0.0),
            Vec3::new(0.0, m, 0.0),
        ],
        [Vec2::new(0.0, 0.0), Vec2::new(u, 0.0), Vec2::new(0.0, v)],
    )
}

#[test]
fn one_repeat_of_512_over_one_meter_is_512_px_per_m() {
    let (p, uv) = tri(1.0, 1.0, 1.0);
    let d = triangle(p, uv, (512, 512)).unwrap();
    assert!((d.px_per_m - 512.0).abs() < 1e-2, "{d:?}");
    assert!((d.along_u - 512.0).abs() < 1e-2 && (d.along_v - 512.0).abs() < 1e-2);
    assert!((d.stretch() - 1.0).abs() < 1e-5);
    assert!((d.area - 0.5).abs() < 1e-5);
    // Twice as big on the surface: half the density.
    let (p, uv) = tri(2.0, 1.0, 1.0);
    let d = triangle(p, uv, (512, 512)).unwrap();
    assert!((d.px_per_m - 256.0).abs() < 1e-2, "{d:?}");
    // Tiling twice over the same surface: twice the density.
    let (p, uv) = tri(1.0, 2.0, 2.0);
    let d = triangle(p, uv, (512, 512)).unwrap();
    assert!((d.px_per_m - 1024.0).abs() < 1e-2, "{d:?}");
}

#[test]
fn u_and_v_stretch_apart() {
    // A square texture over 2 m of u and 1 m of v: twice as dense along v.
    let p = [
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(2.0, 0.0, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
    ];
    let uv = [
        Vec2::new(0.0, 0.0),
        Vec2::new(1.0, 0.0),
        Vec2::new(0.0, 1.0),
    ];
    let d = triangle(p, uv, (256, 256)).unwrap();
    assert!((d.along_u - 128.0).abs() < 1e-2 && (d.along_v - 256.0).abs() < 1e-2);
    assert!((d.stretch() - 2.0).abs() < 1e-5);
    assert!((d.px_per_m - (128.0f32 * 256.0).sqrt()).abs() < 1e-2);
    // A texture twice as wide than tall on the same surface evens them out.
    let d = triangle(p, uv, (512, 256)).unwrap();
    assert!((d.stretch() - 1.0).abs() < 1e-5, "{d:?}");
}

#[test]
fn turned_and_sheared_uvs_keep_the_area_measure() {
    // The same surface with its UVs turned by 90 degrees: the same numbers.
    let (p, _) = tri(1.0, 1.0, 1.0);
    let uv = [
        Vec2::new(0.0, 0.0),
        Vec2::new(0.0, 1.0),
        Vec2::new(-1.0, 0.0),
    ];
    let d = triangle(p, uv, (128, 128)).unwrap();
    assert!((d.px_per_m - 128.0).abs() < 1e-2);
    assert!((d.stretch() - 1.0).abs() < 1e-5);
    // A triangle in any plane of space: the surface is what counts.
    let p = [
        Vec3::new(1.0, 2.0, 3.0),
        Vec3::new(1.0, 2.0, 4.0),
        Vec3::new(1.0, 3.0, 3.0),
    ];
    let uv = [
        Vec2::new(0.0, 0.0),
        Vec2::new(1.0, 0.0),
        Vec2::new(0.0, 1.0),
    ];
    let d = triangle(p, uv, (64, 64)).unwrap();
    assert!((d.px_per_m - 64.0).abs() < 1e-2);
}

#[test]
fn degenerate_triangles_and_collapsed_uvs() {
    let p = [
        Vec3::ZERO,
        Vec3::new(1.0, 0.0, 0.0),
        Vec3::new(2.0, 0.0, 0.0),
    ];
    let uv = [
        Vec2::new(0.0, 0.0),
        Vec2::new(1.0, 0.0),
        Vec2::new(0.0, 1.0),
    ];
    assert_eq!(triangle(p, uv, (64, 64)), None);
    assert_eq!(triangle([Vec3::ZERO; 3], uv, (64, 64)), None);
    // One texel smeared over a real surface: no pixels per meter.
    let (p, _) = tri(1.0, 0.0, 0.0);
    let d = triangle(p, [Vec2::new(0.5, 0.5); 3], (64, 64)).unwrap();
    assert_eq!(
        (d.px_per_m, d.along_u, d.along_v, d.stretch()),
        (0.0, 0.0, 0.0, 0.0)
    );
}

#[test]
fn verdicts_and_view_colors() {
    assert_eq!(verdict(512.0, 512.0, 0.25), Verdict::Ok);
    assert_eq!(verdict(384.0, 512.0, 0.25), Verdict::Ok);
    assert_eq!(verdict(640.0, 512.0, 0.25), Verdict::Ok);
    assert_eq!(verdict(383.0, 512.0, 0.25), Verdict::Under);
    assert_eq!(verdict(641.0, 512.0, 0.25), Verdict::Over);
    // Grey on target, blue under, red over; all the way at 4x either way.
    assert_eq!(view_color(512.0, 512.0, 0.25), VIEW_ON_TARGET);
    assert_eq!(view_color(600.0, 512.0, 0.25), VIEW_ON_TARGET);
    assert_eq!(view_color(128.0, 512.0, 0.25), VIEW_UNDER);
    assert_eq!(view_color(0.0, 512.0, 0.25), VIEW_UNDER);
    assert_eq!(view_color(2048.0, 512.0, 0.25), VIEW_OVER);
    assert_eq!(view_color(99999.0, 512.0, 0.25), VIEW_OVER);
    let halfway = view_color(256.0, 512.0, 0.25);
    assert!(halfway.b > 128 && halfway.r < 128, "{halfway:?}");
    let halfway = view_color(1024.0, 512.0, 0.25);
    assert!(halfway.r > 128 && halfway.g < 128, "{halfway:?}");
    // No target, no color.
    assert_eq!(view_color(10.0, 0.0, 0.25), VIEW_ON_TARGET);
}
