//! The linear blend's CPU reference (`trino_core::lit`, issue #238, ADR
//! 0068) against sums done by hand.

use trino_core::lit::{LinearBlend, add, linear, multiply, over, over_premultiplied, straight};
use trino_core::surface::multiply_encoded;
use trino_core::{Caps, Color, Vec3};

/// The issue's row: sRGB (22, 22, 46) is linear (0.00802, 0.00802,
/// 0.02732); (255, 210, 63) is (1, 0.64448, 0.04971).
const BACK: Color = Color::rgb(22, 22, 46);
const WARM: Color = Color::rgba(255, 210, 63, 23);

fn rgb(c: Color) -> (u8, u8, u8) {
    (c.r, c.g, c.b)
}

#[test]
fn over_and_add_are_the_sums_done_by_hand() {
    // a = 23/255 = 0.0902. Red: 0.0902 + 0.00802 * 0.9098 = 0.0975, which
    // displays as 88; green 0.0654 as 72; blue 0.0293 as 48.
    assert_eq!(rgb(over(BACK, WARM)), (88, 72, 48));
    // Red: 0.00802 + 0.0902 = 0.0982, as 88.4; green 0.0661 as 73; blue
    // 0.0318 as 50.
    assert_eq!(rgb(add(BACK, WARM)), (88, 73, 50));
    // Half a white over black is half the light: 188, not 128.
    let half = Color::rgba(255, 255, 255, 128);
    assert_eq!(rgb(over(Color::BLACK, half)), (188, 188, 188));
}

#[test]
fn the_ends_are_exact() {
    for v in 0..=255u8 {
        let c = Color::rgb(v, 255 - v, v / 2);
        assert_eq!(rgb(over(BACK, c)), rgb(c), "opaque");
        let none = Color::rgba(v, v, v, 0);
        assert_eq!(rgb(over(c, none)), rgb(c), "nothing over");
        assert_eq!(rgb(add(c, none)), rgb(c), "nothing added");
    }
    assert_eq!(rgb(add(Color::WHITE, Color::WHITE)), (255, 255, 255));
}

#[test]
fn a_multiply_is_the_product_done_by_hand() {
    // Half gray over half gray. Encoded: 0.502 * 0.502 = 0.252, 64. In
    // light: 0.2159 squared = 0.0466, which displays as 0.2392, 61.
    let half = Color::rgb(128, 128, 128);
    assert_eq!(rgb(multiply_encoded(half, half)), (64, 64, 64));
    assert_eq!(rgb(multiply(half, half)), (61, 61, 61));
    // Black at half alpha leaves half: 128 of white encoded, 188 in light.
    let shade = Color::rgba(0, 0, 0, 128);
    assert_eq!(rgb(multiply_encoded(Color::WHITE, shade)), (127, 127, 127));
    assert_eq!(rgb(multiply(Color::WHITE, shade)), (187, 187, 187));
    for f in [multiply, multiply_encoded] {
        for v in 0..=255u8 {
            let c = Color::rgb(v, 255 - v, v / 2);
            assert_eq!(rgb(f(c, Color::WHITE)), rgb(c), "white");
            assert_eq!(rgb(f(c, Color::rgba(v, 0, 9, 0))), rgb(c), "nothing");
            assert_eq!(rgb(f(c, Color::BLACK)), (0, 0, 0), "black");
            assert_eq!(rgb(f(Color::WHITE, c)), rgb(c), "over white");
        }
    }
}

#[test]
fn a_premultiplied_source_is_over_by_another_road() {
    let a = WARM.a as f32 / 255.0;
    let src = linear(WARM) * a;
    assert_eq!(over_premultiplied(BACK, src, a), over(BACK, WARM));
    // Nothing covered, light added: what glows are.
    assert_eq!(over_premultiplied(BACK, src, 0.0), add(BACK, WARM));
    assert_eq!(over_premultiplied(BACK, Vec3::ZERO, 1.0), Color::BLACK);
}

#[test]
fn an_encoded_premultiplied_texel_divides_back() {
    // (200, 100, 50) at 128/255, multiplied in encoded values: 100, 50, 25.
    let got = straight(Color::rgba(100, 50, 25, 128));
    assert_eq!((rgb(got), got.a), ((199, 100, 50), 128));
    assert_eq!(straight(Color::rgba(9, 9, 9, 0)), Color::TRANSPARENT);
}

#[test]
fn off_by_default_and_refused_on_the_consoles() {
    assert_eq!(LinearBlend::default(), LinearBlend::OFF);
    assert!(!LinearBlend::OFF.is_on());
    let one = |scene, ui, text| LinearBlend { scene, ui, text }.is_on();
    assert!(one(true, false, false) && one(false, true, false) && one(false, false, true));
    for c in [Caps::N64, Caps::N64_EXPANDED, Caps::N3DS, Caps::N3DS_NEW] {
        assert!(!c.linear_blend);
    }
    for c in [Caps::PC, Caps::WEB] {
        assert!(c.linear_blend);
    }
}
