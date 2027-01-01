//! What a texture's texels are (`kind` on `[sprites.*]`, issue #365, ADR
//! 0121): a color, or numbers a surface is shaded by. The kind decides how
//! the smaller levels are averaged, which formats `auto` weighs, and what is
//! measured against the master: the angle between directions for a normal
//! map, each channel on its own for the rest (a color's PSNR weighs by
//! alpha, which says nothing about a roughness).
//!
//! Channels, the same on every platform that draws them: a normal map is
//! glTF's (+X right, +Y up) in red and green, blue rebuilt by the reader; an
//! `orm` is occlusion, roughness, metal; a height and a gray mask are read
//! from red; `nrh` is a painted layer's normal, roughness and height in one.

use trino_core::mip::{MipAlpha, decode_normal};

/// A texture's `kind` in the manifest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TexKind {
    /// A color with its alpha: what every texture was before kinds.
    #[default]
    Color,
    /// A tangent-space normal map: X in red, Y (up) in green.
    Normal,
    /// Occlusion, roughness, metal in red, green, blue (glTF's order).
    Orm,
    /// One height in red: 0 the deepest, 255 the surface.
    Height,
    /// A weight or a switch: one in red when it is gray, else one a channel.
    Mask,
    /// A painted layer's three maps in one: normal X and Y in red and
    /// green, roughness in blue, height in alpha.
    Nrh,
}

impl TexKind {
    pub const ALL: [TexKind; 6] = [
        TexKind::Color,
        TexKind::Normal,
        TexKind::Orm,
        TexKind::Height,
        TexKind::Mask,
        TexKind::Nrh,
    ];

    /// The manifest's spelling.
    pub const fn name(self) -> &'static str {
        match self {
            TexKind::Color => "color",
            TexKind::Normal => "normal",
            TexKind::Orm => "orm",
            TexKind::Height => "height",
            TexKind::Mask => "mask",
            TexKind::Nrh => "nrh",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }

    /// The kinds a message lists.
    pub fn names() -> String {
        Self::ALL.map(TexKind::name).join(", ")
    }

    /// Numbers, not a color: linear, always with its chain, and only for
    /// the platforms with surface maps (`Caps::surface_maps`).
    pub const fn is_data(self) -> bool {
        !matches!(self, TexKind::Color)
    }

    /// Red and green hold a direction.
    pub const fn has_normal(self) -> bool {
        matches!(self, TexKind::Normal | TexKind::Nrh)
    }

    /// How a data map's smaller levels are averaged; `None` for a color,
    /// whose `mipmaps` and `mip_alpha` say it. A packed layer's normal is
    /// averaged as it is: what the shorter sum loses is flatness from far.
    pub const fn mip(self) -> Option<MipAlpha> {
        match self {
            TexKind::Color => None,
            TexKind::Normal => Some(MipAlpha::Normal),
            TexKind::Orm | TexKind::Height | TexKind::Mask | TexKind::Nrh => Some(MipAlpha::Linear),
        }
    }

    /// The texel that changes nothing: what a surface reads for a map it
    /// has not got.
    pub const fn neutral(self) -> [u8; 4] {
        match self {
            TexKind::Color | TexKind::Mask | TexKind::Height => [255, 255, 255, 255],
            TexKind::Normal => [128, 128, 255, 255],
            TexKind::Orm => [255, 255, 0, 255],
            TexKind::Nrh => [128, 128, 255, 255],
        }
    }

    /// The channels of `rgba` a shader reads as plain numbers (red, green,
    /// blue, alpha), a direction's two left out. A mask's are the ones it
    /// uses: a layers' control weighs three slots, so a gray one has three
    /// (a format of one channel reads back `(r, 0, 0)`), one whose green and
    /// blue are 0 has red alone, and an alpha of 255 all over is none.
    pub fn channels(self, rgba: &[u8]) -> [bool; 4] {
        match self {
            TexKind::Color => [true; 4],
            TexKind::Normal => [false; 4],
            TexKind::Orm => [true, true, true, false],
            TexKind::Height => [true, false, false, false],
            TexKind::Nrh => [false, false, true, true],
            TexKind::Mask => {
                let px = rgba.as_chunks::<4>().0;
                let more = px.iter().any(|p| p[1] != 0 || p[2] != 0);
                let alpha = px.iter().any(|p| p[3] != 255);
                [true, more, more, alpha]
            }
        }
    }

    /// One line on what the texels are, for a report.
    pub const fn describe(self) -> &'static str {
        match self {
            TexKind::Color => "color",
            TexKind::Normal => "normal map",
            TexKind::Orm => "occlusion, roughness, metal",
            TexKind::Height => "height",
            TexKind::Mask => "mask",
            TexKind::Nrh => "packed normal, roughness, height",
        }
    }
}

/// PSNR of each channel against the master's, in dB, every texel the same
/// whatever its alpha (infinite where the bytes are equal).
pub fn psnr_channels(master: &[u8], got: &[u8]) -> [f64; 4] {
    assert_eq!(master.len(), got.len());
    let mut sums = [0u64; 4];
    let (m, g) = (master.as_chunks::<4>().0, got.as_chunks::<4>().0);
    for (a, b) in m.iter().zip(g) {
        for ((sum, a), b) in sums.iter_mut().zip(a).zip(b) {
            *sum += u64::from(a.abs_diff(*b)).pow(2);
        }
    }
    sums.map(|sum| match sum {
        0 => f64::INFINITY,
        _ => 10.0 * (255.0 * 255.0 * m.len() as f64 / sum as f64).log10(),
    })
}

/// How far a normal map's directions are from the master's, in degrees.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AngleError {
    pub mean: f64,
    /// 99 texels in 100 are closer than this.
    pub p99: f64,
}

/// [`AngleError`] over red and green, blue rebuilt on both sides (what a
/// shader compares).
pub fn angle_error(master: &[u8], got: &[u8]) -> AngleError {
    assert_eq!(master.len(), got.len());
    let (m, g) = (master.as_chunks::<4>().0, got.as_chunks::<4>().0);
    let mut angles: Vec<f64> = m
        .iter()
        .zip(g)
        .map(|(a, b)| {
            if a[..2] == b[..2] {
                return 0.0;
            }
            let (a, b) = (decode_normal([a[0], a[1]]), decode_normal([b[0], b[1]]));
            let [a, b] = [a, b].map(|n| n.map(f64::from));
            // The chord, not the arc cosine: that one loses small angles.
            let chord = (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt();
            2.0 * (chord / 2.0).min(1.0).asin().to_degrees()
        })
        .collect();
    if angles.is_empty() {
        return AngleError::default();
    }
    let mean = angles.iter().sum::<f64>() / angles.len() as f64;
    let at = (angles.len() * 99).div_ceil(100) - 1;
    let (_, p99, _) = angles.select_nth_unstable_by(at, f64::total_cmp);
    AngleError { mean, p99: *p99 }
}

/// A DirectX normal map's green points down: this turns it into glTF's
/// (`flip_green = true`). Around 128, the middle: 0 and 1 are both -1.
pub fn flip_green(rgba: &mut [u8]) {
    for p in rgba.as_chunks_mut::<4>().0 {
        p[1] = (256 - u16::from(p[1])).min(255) as u8;
    }
}

/// A map's width, height and RGBA8 texels.
pub type Map<'a> = (u32, u32, &'a [u8]);

/// Paint the light `light` into a color (`bake_light`, for the consoles,
/// which have no maps): each texel times `occlusion * (ambient + (1 -
/// ambient) * max(n . dir, 0))`, over what a flat, open texel gets, so that
/// such a texel keeps its color. The maps may be larger than the color: a
/// texel takes the mean light of what it covers, not the light of a mean
/// slope.
pub fn bake_light(
    (w, h, rgba): (u32, u32, &mut [u8]),
    light: &crate::manifest::BakeLight,
    normal: Option<Map<'_>>,
    orm: Option<Map<'_>>,
) {
    let dir = light.dir.map(f64::from);
    let len = dir.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-6);
    let dir = dir.map(|v| v / len);
    let ambient = f64::from(light.ambient);
    let lit = |n: [f64; 3]| {
        let d = n[0] * dir[0] + n[1] * dir[1] + n[2] * dir[2];
        ambient + (1.0 - ambient) * d.max(0.0)
    };
    let flat = lit([0.0, 0.0, 1.0]).max(1e-3);
    let slope = |p: [u8; 4]| lit(decode_normal([p[0], p[1]]).map(f64::from)) / flat;
    let open = |p: [u8; 4]| f64::from(p[0]) / 255.0;
    // The mean of `f` over the part of `map` the color's texel covers.
    let mean = |map: Option<Map<'_>>, x: u32, y: u32, f: &dyn Fn([u8; 4]) -> f64| {
        let Some((mw, mh, px)) = map else { return 1.0 };
        let span = |i: u32, n: u32, m: u32| {
            let at = |i: u32| (u64::from(i) * u64::from(m) / u64::from(n)) as usize;
            at(i)..at(i + 1).max(at(i) + 1)
        };
        let px = px.as_chunks::<4>().0;
        let (mut sum, mut count) = (0.0, 0.0);
        for my in span(y, h, mh) {
            for mx in span(x, w, mw) {
                sum += f(px[my * mw as usize + mx]);
                count += 1.0;
            }
        }
        sum / count
    };
    for (i, p) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (i as u32 % w, i as u32 / w);
        let k = mean(normal, x, y, &slope) * mean(orm, x, y, &open);
        for c in &mut p[..3] {
            *c = (f64::from(*c) * k + 0.5).clamp(0.0, 255.0) as u8;
        }
    }
}

/// What a normal map's own texels say about it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NormalCheck {
    /// The share of texels within 2 % of unit length, 0..=1; `None` for a
    /// map without blue (two channels, blue left empty or white).
    pub unit_length: Option<f64>,
    /// Its green points down (DirectX): `flip_green = true` mends it.
    /// `None` when the texels can't tell (flat, or one slope only).
    pub flipped: Option<bool>,
}

/// Check `rgba` (`w` x `h`, a normal map that tiles) for the two usual
/// mistakes.
///
/// Green's side is told by the surface the map came from: a height's
/// slopes agree with each other (the change of the X slope along Y is the
/// change of the Y slope along X), and with green upside down they
/// disagree by as much as they should agree.
pub fn check_normal(w: u32, h: u32, rgba: &[u8]) -> NormalCheck {
    let px = rgba.as_chunks::<4>().0;
    let (w, h) = (w as usize, h as usize);
    let blue = px.first().map_or(0, |p| p[2]);
    let has_blue = px.iter().any(|p| p[2] != blue) || (blue != 0 && blue != 255);
    let flat = px.iter().all(|p| p[..2] == px[0][..2]);
    let unit_length = (has_blue && !px.is_empty()).then(|| {
        let unit = |p: &&[u8; 4]| {
            let sum: f64 = p[..3]
                .iter()
                .map(|&v| (f64::from(v) / 127.5 - 1.0).powi(2))
                .sum();
            (sum.sqrt() - 1.0).abs() <= 0.02
        };
        px.iter().filter(unit).count() as f64 / px.len() as f64
    });
    if flat || w < 2 || h < 2 || px.len() != w * h {
        return NormalCheck {
            unit_length,
            flipped: None,
        };
    }
    // Slopes along +X and along +Y down the picture, as glTF's green says.
    let slope = |x: usize, y: usize| {
        let p = px[(y % h) * w + x % w];
        let n = decode_normal([p[0], p[1]]).map(f64::from);
        let z = n[2].max(0.05);
        (-n[0] / z, n[1] / z)
    };
    // How far the two changes are apart over the whole map, as it is and with
    // green turned: a seam or a hand-drawn detail is outvoted.
    let (mut as_is, mut turned) = (0.0, 0.0);
    for y in 0..h {
        for x in 0..w {
            let ((px0, py0), (px1, py1)) = (slope(x, y), slope(x + 1, y));
            let ((qx0, qy0), (qx1, qy1)) = (slope(x, y + 1), slope(x + 1, y + 1));
            // Averaged on both sides of the quad's middle, so that the two
            // changes are of the same place.
            let dx_dy = (qx0 + qx1 - px0 - px1) / 2.0;
            let dy_dx = (py1 + qy1 - py0 - qy0) / 2.0;
            as_is += (dx_dy - dy_dx).powi(2);
            turned += (dx_dy + dy_dx).powi(2);
        }
    }
    // A third of the other, or the map does not say.
    let flipped = if as_is > 3.0 * turned {
        Some(true)
    } else if turned > 3.0 * as_is {
        Some(false)
    } else {
        None
    };
    NormalCheck {
        unit_length,
        flipped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bumps that tile, as a height in texels, and their normal map.
    fn bumps(side: u32) -> Vec<u8> {
        let tau = std::f64::consts::TAU;
        let s = f64::from(side);
        let h = |x: u32, y: u32| {
            let (x, y) = (f64::from(x % side) / s * tau, f64::from(y % side) / s * tau);
            2.0 * ((2.0 * x).sin() * (3.0 * y).cos() + 0.5 * (x + 2.0 * y).sin())
        };
        let mut out = Vec::new();
        for y in 0..side {
            for x in 0..side {
                let dx = (h(x + 1, y) - h(x + side - 1, y)) / 2.0;
                let down = (h(x, y + 1) - h(x, y + side - 1)) / 2.0;
                let n = [-dx, down, 1.0];
                let len = n.iter().map(|v| v * v).sum::<f64>().sqrt();
                out.extend(n.map(|v| (v / len * 127.5 + 127.5).round() as u8));
                out.push(255);
            }
        }
        out
    }

    #[test]
    fn kinds_read_back_and_say_their_chain() {
        for k in TexKind::ALL {
            assert_eq!(TexKind::parse(k.name()), Some(k));
            assert_eq!(k.mip().is_some(), k.is_data());
            assert!(k.mip().is_none_or(|m| !m.is_color()));
        }
        assert_eq!(TexKind::parse("Normal"), None);
        assert_eq!(TexKind::default(), TexKind::Color);
    }

    #[test]
    fn a_mask_uses_the_channels_it_has() {
        let gray = [10, 10, 10, 255, 200, 200, 200, 255];
        assert_eq!(TexKind::Mask.channels(&gray), [true, true, true, false]);
        let red = [10, 0, 0, 255, 200, 0, 0, 255];
        assert_eq!(TexKind::Mask.channels(&red), [true, false, false, false]);
        let four = [10, 20, 10, 255, 200, 200, 200, 90];
        assert_eq!(TexKind::Mask.channels(&four), [true; 4]);
    }

    /// One step in 255 on one channel of every texel is 48.13 dB.
    #[test]
    fn channels_are_measured_apart_and_invisible_texels_count() {
        let a = [10u8, 20, 30, 0].repeat(16);
        let b = [11u8, 20, 30, 0].repeat(16);
        let got = psnr_channels(&a, &b);
        assert!((got[0] - 48.1308).abs() < 1e-3, "{got:?}");
        assert!(got[1..].iter().all(|v| v.is_infinite()));
    }

    #[test]
    fn the_angle_is_the_angle() {
        let flat = [128u8, 128, 255, 255].repeat(100);
        assert_eq!(angle_error(&flat, &flat), AngleError::default());
        // One texel in a hundred leans 30 degrees (sin = 0.5): the mean
        // sees it, and 99 in 100 don't.
        let mut got = flat.clone();
        got[0] = 192;
        let e = angle_error(&flat, &got);
        assert!((e.mean - 0.30).abs() < 0.01, "{e:?}");
        assert_eq!(e.p99, 0.0);
        got[4] = 192;
        let e = angle_error(&flat, &got);
        assert!((e.p99 - 30.0).abs() < 0.5, "{e:?}");
    }

    #[test]
    fn a_flipped_map_is_found_and_mended() {
        let mut map = bumps(64);
        let good = check_normal(64, 64, &map);
        assert_eq!(good.flipped, Some(false));
        assert!(good.unit_length.unwrap() > 0.99, "{good:?}");
        flip_green(&mut map);
        assert_eq!(check_normal(64, 64, &map).flipped, Some(true));
        flip_green(&mut map);
        assert_eq!(map, bumps(64));
    }

    #[test]
    fn a_painted_light_keeps_flat_texels_and_shades_the_rest() {
        let light = crate::manifest::BakeLight {
            normal: None,
            orm: None,
            dir: [0.6, 0.0, 0.8],
            ambient: 0.5,
        };
        // A color of 2x1 over a map of 4x2: flat on the left, leaning away
        // from the light on the right (X = -0.6, so its light is the
        // ambient plus 0.5 * 0.28).
        let (flat, away) = ([128u8, 128, 255, 255], [51u8, 128, 230, 255]);
        let map = [flat, flat, away, away, flat, flat, away, away].concat();
        let mut color = [200u8, 100, 50, 255, 200, 100, 50, 7];
        bake_light((2, 1, &mut color), &light, Some((4, 2, &map)), None);
        // 0.5 + 0.5 * 0.28 = 0.64 over the flat texel's 0.9.
        assert_eq!(color[..4], [200, 100, 50, 255]);
        assert!(color[4].abs_diff(142) <= 1 && color[5].abs_diff(71) <= 1);
        assert_eq!(color[7], 7, "alpha is not light");
        // Half open: half the light.
        let orm = [128u8, 255, 0, 255];
        let mut color = [200u8, 100, 50, 255];
        bake_light((1, 1, &mut color), &light, None, Some((1, 1, &orm)));
        assert_eq!(color, [100, 50, 25, 255]);
    }

    /// Ridges that only run one way, and a flat map, say nothing about
    /// green; an edited blue is not unit.
    #[test]
    fn a_map_that_cannot_tell_is_not_judged() {
        let mut ridges = Vec::new();
        for i in 0..32 * 32 {
            let lean = [90u8, 128, 165, 128][(i % 32) / 8];
            ridges.extend([lean, 128, 250, 255]);
        }
        assert_eq!(check_normal(32, 32, &ridges).flipped, None);
        let flat = [128u8, 128, 255, 255].repeat(64);
        let c = check_normal(8, 8, &flat);
        assert_eq!(c.flipped, None);
        let gray = [128u8, 128, 128, 255].repeat(64);
        assert_eq!(check_normal(8, 8, &gray).unit_length, Some(0.0));
        // Two channels only: blue has nothing to say.
        let two = [140u8, 120, 0, 255].repeat(64);
        assert_eq!(check_normal(8, 8, &two).unit_length, None);
    }
}
