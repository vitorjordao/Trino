//! Data maps made from other pictures (issue #365): a normal map from a
//! height field, and occlusion, roughness and metalness packed in one. What
//! `cargo xtask texture normal-from-height` and `texture pack-orm` write: a
//! master, kept beside the others.

use std::path::Path;

use trino_core::surface_set::normal_from_height as texel_normal;

/// One channel of a picture, 0..=1. A 16-bit file keeps its 16 bits: an
/// 8-bit height has steps, and a normal map shows each one as a line.
#[derive(Clone, Debug)]
pub struct Gray {
    pub width: u32,
    pub height: u32,
    /// Bits a channel in the file (8 or 16; fewer read as 8).
    pub bits: u8,
    pub values: Vec<f32>,
}

impl Gray {
    /// The red channel of a PNG (its gray, when it is gray).
    pub fn load(path: &Path) -> Result<Gray, String> {
        let at = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let file = std::fs::File::open(path).map_err(|e| at(&e))?;
        let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
        decoder.set_transformations(png::Transformations::EXPAND);
        let mut reader = decoder.read_info().map_err(|e| at(&e))?;
        let size = reader
            .output_buffer_size()
            .ok_or_else(|| at(&"image too large"))?;
        let mut buf = vec![0; size];
        let info = reader.next_frame(&mut buf).map_err(|e| at(&e))?;
        buf.truncate(info.buffer_size());
        let wide = info.bit_depth == png::BitDepth::Sixteen;
        let step = info.color_type.samples() * if wide { 2 } else { 1 };
        let values = buf
            .chunks_exact(step)
            .map(|p| match wide {
                true => f32::from(u16::from_be_bytes([p[0], p[1]])) / 65535.0,
                false => f32::from(p[0]) / 255.0,
            })
            .collect();
        Ok(Gray {
            width: info.width,
            height: info.height,
            bits: if wide { 16 } else { 8 },
            values,
        })
    }

    /// The value at a texel: past an edge, the other side's (`wrap`) or the
    /// edge's own.
    fn at(&self, x: i32, y: i32, wrap: bool) -> f32 {
        let (w, h) = (self.width as i32, self.height as i32);
        let (x, y) = match wrap {
            true => (x.rem_euclid(w), y.rem_euclid(h)),
            false => (x.clamp(0, w - 1), y.clamp(0, h - 1)),
        };
        self.values[(y * w + x) as usize]
    }
}

/// The normal map of a height field whose white stands `span` metres over
/// its black, `tile` metres wide (its texels are square). RGBA8, the third
/// part of the direction in blue as most tools write it.
pub fn normal_from_height(h: &Gray, span: f32, tile: f32, wrap: bool) -> Vec<u8> {
    let over = span / (tile / h.width as f32);
    let sample = |x: i32, y: i32| h.at(x, y, wrap);
    let mut out = Vec::with_capacity(h.values.len() * 4);
    for y in 0..h.height as i32 {
        for x in 0..h.width as i32 {
            let [r, g] = texel_normal(&sample, x, y, over);
            let n = trino_core::mip::decode_normal([r, g]);
            out.extend([r, g, trino_core::mip::encode_unit(n[2]), 255]);
        }
    }
    out
}

/// How far the steepest texel of a normal map leans, in degrees. Past about
/// 75 the height is too tall for its tile, and light breaks into noise.
pub fn steepest(rgba: &[u8]) -> f64 {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .map(|t| trino_core::mip::decode_normal([t[0], t[1]])[2])
        .fold(1.0f32, f32::min)
        .clamp(0.0, 1.0)
        .acos()
        .to_degrees()
        .into()
}

/// Where a channel of a packed map comes from.
#[derive(Clone, Debug)]
pub enum Channel {
    Map(Gray),
    Level(f32),
}

impl Channel {
    /// Smoothness as roughness, and back.
    pub fn inverted(self) -> Channel {
        match self {
            Channel::Level(v) => Channel::Level(1.0 - v),
            Channel::Map(mut g) => {
                for v in &mut g.values {
                    *v = 1.0 - *v;
                }
                Channel::Map(g)
            }
        }
    }

    fn byte(&self, i: usize) -> u8 {
        let v = match self {
            Channel::Map(g) => g.values[i],
            Channel::Level(v) => *v,
        };
        (v * 255.0 + 0.5) as u8
    }
}

/// Occlusion in red, roughness in green, metalness in blue (glTF's order).
/// What is not given is open, rough and no metal. The pictures have one
/// size, and there is at least one.
pub fn pack_orm(
    occlusion: Option<Channel>,
    roughness: Option<Channel>,
    metal: Option<Channel>,
) -> Result<(u32, u32, Vec<u8>), String> {
    let of = [
        ("occlusion", occlusion.unwrap_or(Channel::Level(1.0))),
        ("roughness", roughness.unwrap_or(Channel::Level(1.0))),
        ("metal", metal.unwrap_or(Channel::Level(0.0))),
    ];
    let mut size = None;
    for (name, c) in &of {
        let Channel::Map(g) = c else { continue };
        match size {
            None => size = Some((*name, g.width, g.height)),
            Some((first, w, h)) if (w, h) != (g.width, g.height) => {
                return Err(format!(
                    "{name} is {}x{} and {first} is {w}x{h}: one size for the three",
                    g.width, g.height
                ));
            }
            Some(_) => {}
        }
    }
    let Some((_, w, h)) = size else {
        return Err(
            "three numbers need no picture: put them in the material (gloss, metal)".into(),
        );
    };
    let rgba = (0..w as usize * h as usize)
        .flat_map(|i| [of[0].1.byte(i), of[1].1.byte(i), of[2].1.byte(i), 255])
        .collect();
    Ok((w, h, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray(width: u32, height: u32, f: impl Fn(u32, u32) -> f32) -> Gray {
        let values = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .map(|(x, y)| f(x, y))
            .collect();
        Gray {
            width,
            height,
            bits: 16,
            values,
        }
    }

    #[test]
    fn a_repeating_height_has_no_seam_and_a_clamped_one_does() {
        let wave = |x: u32| (f64::from(x) / 16.0 * std::f64::consts::TAU).sin() * 0.5 + 0.5;
        let h = gray(16, 8, |x, _| wave(x) as f32);
        let wrapped = normal_from_height(&h, 0.01, 0.16, true);
        // The first texel's slope is the wave's own at 0, its steepest.
        let first = wrapped[0];
        assert!(first < 110, "{first}");
        assert_eq!(wrapped[1], 128, "no slope down the picture");
        let clamped = normal_from_height(&h, 0.01, 0.16, false);
        assert!(clamped[0] > first, "half the slope at a cut edge");
        let (lean, by_hand) = (steepest(&wrapped), 1.0f64);
        // 10 mm of wave over 160 mm: a slope of 0.5 · τ / 16 a texel.
        let slope = by_hand * 0.5 * (std::f64::consts::TAU / 16.0).sin();
        assert!((lean - slope.atan().to_degrees()).abs() < 1.0, "{lean}");
    }

    #[test]
    fn three_sources_become_one_picture() {
        let ao = gray(2, 1, |x, _| x as f32);
        let smooth = gray(2, 1, |x, _| 0.25 + 0.5 * x as f32);
        let (w, h, rgba) = pack_orm(
            Some(Channel::Map(ao)),
            Some(Channel::Map(smooth).inverted()),
            Some(Channel::Level(1.0)),
        )
        .unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(rgba, [0, 191, 255, 255, 255, 64, 255, 255]);
        let e = pack_orm(
            Some(Channel::Map(gray(2, 1, |_, _| 0.0))),
            Some(Channel::Map(gray(4, 1, |_, _| 0.0))),
            None,
        )
        .unwrap_err();
        assert!(e.contains("roughness is 4x1 and occlusion is 2x1"), "{e}");
        assert!(pack_orm(None, Some(Channel::Level(0.5)), None).is_err());
    }
}
