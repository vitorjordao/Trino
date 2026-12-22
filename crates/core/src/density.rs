//! Display density: how many physical pixels one logical pixel covers
//! ([`Platform::display_density`](crate::Platform::display_density), issue
//! #200).
//!
//! A **logical pixel** is the CSS pixel: 1/96 inch at arm's length, whatever
//! the screen's own resolution. A phone's browser reports a
//! `devicePixelRatio` of 2 to 4, a desktop window the operating system's
//! scale factor (1.25 at "125 %", 2 on a Retina display). The game's own
//! picture is smaller still: the PC and the Web render at the output size
//! divided by an integer pixel scale
//! ([`DisplayInfo::pixel_scale`](crate::DisplayInfo::pixel_scale)).
//!
//! A touch target should have the same *physical* size on every device, so
//! a game sizes it in logical pixels (44 is the usual minimum) and turns
//! that into picture pixels with [`picture_px`]:
//!
//! ```
//! use trino_core::density::picture_px;
//! // A phone at ratio 3 with the picture at a third of the output: 44
//! // logical pixels are 44 picture pixels.
//! assert_eq!(picture_px(44.0, 3.0, 3), 44.0);
//! // A desktop window at ratio 1.25, one picture pixel per output pixel.
//! assert_eq!(picture_px(44.0, 1.25, 1), 55.0);
//! ```
//!
//! The consoles have one fixed screen: their density is [`DEFAULT`] (1) and
//! the picture is the screen.

/// The density of a platform that doesn't know: one physical pixel per
/// logical pixel. The consoles' value.
pub const DEFAULT: f32 = 1.0;
/// The smallest density a host reports (a browser zoomed far out).
pub const MIN: f32 = 0.25;
/// The largest density a host reports (no screen has more).
pub const MAX: f32 = 8.0;
/// The dots per inch a density of 1 stands for (the CSS reference pixel).
pub const REFERENCE_DPI: f32 = 96.0;

/// A raw ratio a host read from the system, made safe to divide by: not a
/// number or not positive is [`DEFAULT`], the rest is clamped to
/// [`MIN`]..=[`MAX`].
pub fn sanitize(raw: f32) -> f32 {
    if raw.is_nan() || raw <= 0.0 {
        return DEFAULT;
    }
    raw.clamp(MIN, MAX)
}

/// A density in dots per inch, on the CSS reference (96 per logical inch).
pub fn dpi(density: f32) -> f32 {
    sanitize(density) * REFERENCE_DPI
}

/// The density a screen of `dpi` dots per inch has (the inverse of [`dpi`]).
pub fn from_dpi(dpi: f32) -> f32 {
    sanitize(dpi / REFERENCE_DPI)
}

/// How many pixels of the game's picture `logical` logical pixels cover:
/// `logical * density / pixel_scale`. `pixel_scale` is
/// [`DisplayInfo::pixel_scale`](crate::DisplayInfo::pixel_scale) (0 and 1
/// both mean one picture pixel per output pixel; a platform without
/// [`display`](crate::Platform::display) is 1).
pub fn picture_px(logical: f32, density: f32, pixel_scale: u8) -> f32 {
    logical * sanitize(density) / pixel_scale.max(1) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonsense_becomes_the_default_and_the_rest_is_clamped() {
        for bad in [0.0, -1.0, f32::NAN, -0.0] {
            assert_eq!(sanitize(bad), DEFAULT, "{bad}");
        }
        assert_eq!(sanitize(f32::INFINITY), MAX);
        assert_eq!(sanitize(f32::NEG_INFINITY), DEFAULT);
        assert_eq!(sanitize(100.0), MAX);
        assert_eq!(sanitize(0.01), MIN);
        assert_eq!(sanitize(1.25), 1.25);
        assert_eq!(sanitize(2.0), 2.0);
    }

    #[test]
    fn dpi_is_96_per_logical_pixel_and_round_trips() {
        assert_eq!(dpi(1.0), 96.0);
        assert_eq!(dpi(2.0), 192.0);
        assert_eq!(from_dpi(96.0), 1.0);
        assert_eq!(from_dpi(144.0), 1.5);
        assert_eq!(from_dpi(f32::NAN), DEFAULT);
        assert_eq!(from_dpi(0.0), DEFAULT);
        for d in [0.5, 1.0, 1.25, 1.5, 2.0, 3.0] {
            assert_eq!(from_dpi(dpi(d)), d);
        }
    }

    #[test]
    fn a_touch_target_keeps_its_physical_size_across_screens() {
        // 44 logical pixels on four machines: the console (ratio 1, the
        // picture is the screen), a 1080p desktop, a Retina laptop drawn at
        // pixel scale 2, a phone at ratio 3 drawn at pixel scale 3.
        assert_eq!(picture_px(44.0, 1.0, 1), 44.0);
        assert_eq!(picture_px(44.0, 1.25, 1), 55.0);
        assert_eq!(picture_px(44.0, 2.0, 2), 44.0);
        assert_eq!(picture_px(44.0, 3.0, 3), 44.0);
        // Scale 0 is "auto, unknown": one picture pixel per output pixel.
        assert_eq!(picture_px(44.0, 2.0, 0), 88.0);
        // A bad density can't zero or blow up the target.
        assert_eq!(picture_px(44.0, f32::NAN, 1), 44.0);
        assert_eq!(picture_px(44.0, 1000.0, 1), 44.0 * MAX);
    }
}
