//! What an opaque draw leaves out of the picture (`cut.wgsl`): the texels
//! under its texture's cutoff (ADR 0085) and, while one level of detail takes
//! another's place, the pixels the other level has (ADR 0132). Both go the
//! same way, through the cutout pipelines, so a draw that does neither is the
//! draw it always was.

use trino_core::{Color, LodFade, ModelParams};

/// The first alpha a texture cut at one half keeps, the cut of a mask with
/// no cutoff asked for.
pub(super) const HALF: u8 = 128;

/// The first alpha (0..=255) that `cutoff` keeps: 0 keeps every one, and one
/// that is no number is a half.
pub(super) fn first_kept(cutoff: f32) -> u8 {
    if cutoff.is_nan() {
        return HALF;
    }
    // (An alpha a game names as `n / 255` keeps `n`, whatever the division
    // rounded to.)
    (cutoff.clamp(0.0, 1.0) * 255.0 - 1e-3).ceil() as u8
}

/// A draw's share of a change of detail: how many of sixteen pixels the level
/// that comes has (1..=15), and bit 4 on the one that goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Share(u8);

impl Share {
    const OUT: u8 = 16;

    /// How many of sixteen pixels this draw has.
    fn own(self) -> u8 {
        let n = self.0 & 15;
        if self.0 & Self::OUT == 0 { n } else { 16 - n }
    }

    /// Has it more than the other level? One of the two at every moment: what
    /// can't be shared out (a toon outline's hull) is that one's.
    pub fn leads(self) -> bool {
        self.own() > 8 || self.own() == 8 && self.0 & Self::OUT == 0
    }

    /// Is it the level that comes? What would add up if both drew it (a
    /// shadow's blob) is that one's.
    pub fn comes(self) -> bool {
        self.0 & Self::OUT == 0
    }

    /// `params` with the draw's share for an opacity: what blends has no
    /// pixels to give away, it fades.
    pub fn faded(self, params: &ModelParams) -> ModelParams {
        ModelParams {
            tint: self.faded_color(params.tint),
            ..*params
        }
    }

    pub fn faded_color(self, c: Color) -> Color {
        Color {
            a: self.faded_alpha(c.a),
            ..c
        }
    }

    pub fn faded_alpha(self, a: u8) -> u8 {
        ((a as u32 * self.own() as u32 + 8) / 16) as u8
    }
}

/// How much of a draw there is under `Renderer::set_lod_fade`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Fading {
    /// All of it: no change of detail, or this level's end of one.
    #[default]
    Whole,
    /// None yet, or no more.
    Nothing,
    Part(Share),
}

impl Fading {
    pub fn of(fade: Option<LodFade>) -> Fading {
        let Some(f) = fade else {
            return Fading::Whole;
        };
        // The cells of the pattern that `LodFade::has` gives the level that
        // comes.
        match ((f.amount as u16 + 7) / 16, f.out) {
            (0, false) | (16, true) => Fading::Nothing,
            (0, true) | (16, false) => Fading::Whole,
            (n, out) => Fading::Part(Share(n as u8 | if out { Share::OUT } else { 0 })),
        }
    }

    pub fn share(self) -> Option<Share> {
        match self {
            Fading::Part(s) => Some(s),
            _ => None,
        }
    }
}

/// What an opaque draw leaves out, as `cut.wgsl` reads it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cut(u16);

impl Cut {
    /// The texels under `first` (0: none).
    pub fn at(first: u8) -> Cut {
        Cut(first as u16)
    }

    pub fn with_share(self, s: Share) -> Cut {
        Cut(self.0 & 255 | (s.0 as u16) << 8)
    }

    pub fn first(self) -> u8 {
        self.0 as u8
    }

    /// The five bits of a change of detail, 0 without one.
    pub fn share_bits(self) -> u32 {
        (self.0 >> 8) as u32
    }

    /// From [`bits`](Self::bits).
    pub fn of_bits(bits: u16) -> Cut {
        Cut(bits)
    }

    /// The whole number, exact in an `f32`.
    pub fn bits(self) -> u16 {
        self.0
    }

    /// Over the two mode bits of a CPU triangle's texture (`TriVertex::tex`).
    pub fn in_mode(self) -> u16 {
        self.0 << 8 | (self.0 >> 8) << 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `cut_at` in the shader: halfway below the first alpha kept.
    fn cut_at(first: u8) -> f32 {
        if first == HALF {
            0.5
        } else {
            (first as f32 - 0.5) / 255.0
        }
    }

    #[test]
    fn a_cutoff_keeps_the_alphas_it_says() {
        assert_eq!(first_kept(0.5), HALF);
        assert_eq!((first_kept(0.0), first_kept(-3.0)), (0, 0));
        assert_eq!((first_kept(1.0), first_kept(7.0)), (255, 255));
        assert_eq!(first_kept(f32::NAN), HALF);
        for n in 0..=255u8 {
            // An alpha said as it is kept, and the cut between it and the
            // one below.
            assert_eq!(first_kept(n as f32 / 255.0), n);
            let cut = cut_at(n);
            assert!(n as f32 / 255.0 > cut);
            assert!(n == 0 || (n - 1) as f32 / 255.0 < cut);
        }
    }

    /// `cut_out`'s pattern.
    fn shader_leaves_out(cut: Cut, x: u32, y: u32) -> bool {
        let cut = cut.bits() as u32;
        let share = cut >> 8 & 15;
        if share == 0 {
            return false;
        }
        let (a, b) = ((x ^ y) & 3, y & 3);
        let rank = (a & 1) << 3 | (b & 1) << 2 | (a & 2) | (b & 2) >> 1;
        (rank < share) == (cut & 4096 != 0)
    }

    /// Every amount, both levels: the shader's pixels are the core's.
    #[test]
    fn the_shaders_share_is_the_cores() {
        for amount in 0..=255u8 {
            for out in [false, true] {
                let fade = LodFade { amount, out };
                let fading = Fading::of(Some(fade));
                for (x, y) in (0..8).flat_map(|y| (0..8).map(move |x| (x, y))) {
                    let has = match fading {
                        Fading::Whole => true,
                        Fading::Nothing => false,
                        Fading::Part(s) => !shader_leaves_out(Cut::at(0).with_share(s), x, y),
                    };
                    assert_eq!(has, fade.has(x, y), "{fade:?} at {x}, {y}");
                }
            }
        }
    }

    #[test]
    fn one_level_leads_and_the_shares_add_up() {
        for amount in 0..=255u8 {
            let [a, b] = [false, true].map(|out| Fading::of(Some(LodFade { amount, out })));
            let (Some(a), Some(b)) = (a.share(), b.share()) else {
                assert!(a.share().is_none() && b.share().is_none() && a != b);
                continue;
            };
            assert_eq!(a.own() + b.own(), 16);
            assert!(a.leads() != b.leads() && a.comes() && !b.comes());
            let glass = Color::rgba(1, 2, 3, 160);
            let sum = a.faded_color(glass).a as u32 + b.faded_color(glass).a as u32;
            assert!(sum.abs_diff(160) <= 1, "{sum} at {amount}");
        }
    }

    #[test]
    fn a_cut_keeps_its_parts_wherever_it_travels() {
        let s = Fading::of(Some(LodFade {
            amount: 100,
            out: true,
        }));
        let c = Cut::at(77).with_share(s.share().unwrap());
        assert_eq!((c.first(), c.share_bits()), (77, 16 | 6));
        assert_eq!(c.in_mode() & 3, 0);
        assert_eq!((c.in_mode() >> 8, c.in_mode() >> 2 & 31), (77, 16 | 6));
        // (Without a share, the bits it always had.)
        assert_eq!(Cut::at(77).in_mode(), 77 << 8);
    }
}
