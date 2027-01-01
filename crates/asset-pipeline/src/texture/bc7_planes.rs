//! BC7 for pictures of numbers (issue #365): one channel of each block on a
//! ramp and indices of its own, modes 4 and 5.
//!
//! Mode 6, all the colors have, lays a block's texels on one line through the
//! four channels. Occlusion, roughness and metalness don't rise and fall
//! together, and there the line is a poor guess. These two modes lay three
//! channels on a line and the fourth, any of them, beside it. A block takes
//! whichever is nearest, mode 6 included.
//!
//! Whole numbers, `f32` sums and a square root: the same bytes on every
//! machine. `bcdec_rs` reads them back in the tests.

/// What a texel's index weighs, of 64.
const TWO_BITS: &[u32] = &[0, 21, 43, 64];
const THREE_BITS: &[u32] = &[0, 9, 18, 27, 37, 46, 55, 64];

/// A mode: the bits of an endpoint and the steps between two, for the three
/// channels on the line and for the one alone.
struct Mode {
    number: u32,
    line: (u32, &'static [u32]),
    alone: (u32, &'static [u32]),
}

const MODES: [Mode; 3] = [
    Mode {
        number: 5,
        line: (7, TWO_BITS),
        alone: (8, TWO_BITS),
    },
    Mode {
        number: 4,
        line: (5, TWO_BITS),
        alone: (6, THREE_BITS),
    },
    Mode {
        number: 4,
        line: (5, THREE_BITS),
        alone: (6, TWO_BITS),
    },
];

/// `N` channels of a block on one line.
struct Fit<const N: usize> {
    error: u32,
    /// The two ends, in the mode's bits.
    ends: [[u32; N]; 2],
    index: [u8; 16],
}

/// The 8-bit value the GPU makes of an end.
fn expand(q: u32, bits: u32) -> u32 {
    let v = q << (8 - bits);
    v | (v >> bits)
}

impl<const N: usize> Fit<N> {
    /// The nearest step of every texel between two ends.
    fn of(px: &[[u8; N]; 16], ends: [[f32; N]; 2], bits: u32, steps: &[u32]) -> Self {
        let top = ((1u32 << bits) - 1) as f32;
        let ends = ends.map(|e| e.map(|v| (v * top / 255.0 + 0.5).clamp(0.0, top) as u32));
        let [a, b] = ends.map(|e| e.map(|q| expand(q, bits)));
        let mut fit = Fit {
            error: 0,
            ends,
            index: [0; 16],
        };
        for (t, index) in px.iter().zip(&mut fit.index) {
            let mut least = u32::MAX;
            for (k, w) in steps.iter().enumerate() {
                let mut e = 0;
                for c in 0..N {
                    let v = ((64 - w) * a[c] + w * b[c] + 32) >> 6;
                    e += v.abs_diff(u32::from(t[c])).pow(2);
                }
                if e < least {
                    (least, *index) = (e, k as u8);
                }
            }
            fit.error += least;
        }
        fit
    }

    /// The ends along the widest direction of the texels, then better ones for
    /// the steps the texels took, while that helps.
    fn best(px: &[[u8; N]; 16], bits: u32, steps: &[u32]) -> Self {
        let at = px.map(|t| t.map(f32::from));
        let mean: [f32; N] = core::array::from_fn(|c| at.iter().map(|p| p[c]).sum::<f32>() / 16.0);
        let mut cov = [[0f32; N]; N];
        for p in &at {
            for i in 0..N {
                for j in 0..N {
                    cov[i][j] += (p[i] - mean[i]) * (p[j] - mean[j]);
                }
            }
        }
        // (From the widest channel's own row: a start across the texels'
        // direction would never find it.)
        let widest = (0..N).fold(0, |w, i| if cov[i][i] > cov[w][w] { i } else { w });
        let mut axis = cov[widest];
        for _ in 0..8 {
            let len = axis.iter().map(|v| v * v).sum::<f32>().sqrt();
            if len < 1e-6 {
                axis = [0.0; N];
                break;
            }
            let unit = axis.map(|v| v / len);
            axis = core::array::from_fn(|i| (0..N).map(|j| cov[i][j] * unit[j]).sum());
        }
        let len = axis.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
        let axis = axis.map(|v| v / len);
        let (mut lo, mut hi) = (0f32, 0f32);
        for p in &at {
            let t: f32 = (0..N).map(|c| (p[c] - mean[c]) * axis[c]).sum();
            (lo, hi) = (lo.min(t), hi.max(t));
        }
        let end = |t: f32| core::array::from_fn(|c| (mean[c] + t * axis[c]).clamp(0.0, 255.0));
        let mut fit = Fit::of(px, [end(lo), end(hi)], bits, steps);
        for _ in 0..4 {
            if fit.error == 0 {
                break;
            }
            let Some(ends) = refit(&at, &fit.index, steps) else {
                break;
            };
            let next = Fit::of(px, ends, bits, steps);
            if next.error >= fit.error {
                break;
            }
            fit = next;
        }
        fit
    }

    /// The first texel's index has a bit less: it is in the lower half, the
    /// ends swapped when it isn't.
    fn anchored(mut self, steps: &[u32]) -> Self {
        let last = steps.len() as u8 - 1;
        if self.index[0] > last / 2 {
            self.ends.swap(0, 1);
            self.index = self.index.map(|k| last - k);
        }
        self
    }
}

/// Least-squares ends for the steps taken, or `None` when they are all one.
fn refit<const N: usize>(
    at: &[[f32; N]; 16],
    index: &[u8; 16],
    steps: &[u32],
) -> Option<[[f32; N]; 2]> {
    let (mut aa, mut ab, mut bb) = (0f32, 0f32, 0f32);
    let (mut ax, mut bx) = ([0f32; N], [0f32; N]);
    for (t, k) in at.iter().zip(index) {
        let b = steps[usize::from(*k)] as f32 / 64.0;
        let a = 1.0 - b;
        aa += a * a;
        ab += a * b;
        bb += b * b;
        for c in 0..N {
            ax[c] += a * t[c];
            bx[c] += b * t[c];
        }
    }
    let det = aa * bb - ab * ab;
    (det.abs() >= 1e-6).then(|| {
        [
            core::array::from_fn(|c| ((ax[c] * bb - bx[c] * ab) / det).clamp(0.0, 255.0)),
            core::array::from_fn(|c| ((bx[c] * aa - ax[c] * ab) / det).clamp(0.0, 255.0)),
        ]
    })
}

/// A block's bits, the first one lowest.
struct Bits(u128, u32);

impl Bits {
    fn put(&mut self, v: u32, bits: u32) {
        self.0 |= u128::from(v) << self.1;
        self.1 += bits;
    }

    fn indices(&mut self, index: &[u8; 16], steps: &[u32]) {
        let bits = steps.len().trailing_zeros();
        self.put(index[0].into(), bits - 1);
        for k in &index[1..] {
            self.put((*k).into(), bits);
        }
    }
}

/// One 4 x 4 block of row-major RGBA8 as BC7, in the best of modes 4, 5 and 6.
pub fn encode_block(block: &[[u8; 4]; 16]) -> [u8; 16] {
    let (mut least, mut best) = super::bc::bc7_mode6(block);
    // The channel alone is stored as alpha: rotation 0 is alpha itself, 1 to
    // 3 trade it for red, green and blue.
    for rotation in 0..4usize {
        let alone = (rotation + 3) % 4;
        let turned = block.map(|mut t| {
            t.swap(alone, 3);
            t
        });
        let (line, own) = (turned.map(|t| [t[0], t[1], t[2]]), turned.map(|t| [t[3]]));
        for mode in &MODES {
            if least == 0 {
                return best;
            }
            let line_fit = Fit::best(&line, mode.line.0, mode.line.1);
            if line_fit.error >= least {
                continue;
            }
            let own_fit = Fit::best(&own, mode.alone.0, mode.alone.1);
            let error = line_fit.error + own_fit.error;
            if error < least {
                least = error;
                best = pack(
                    mode,
                    rotation as u32,
                    &line_fit.anchored(mode.line.1),
                    &own_fit.anchored(mode.alone.1),
                );
            }
        }
    }
    best
}

fn pack(mode: &Mode, rotation: u32, line: &Fit<3>, alone: &Fit<1>) -> [u8; 16] {
    let mut bits = Bits(0, 0);
    bits.put(1 << mode.number, mode.number + 1);
    bits.put(rotation, 2);
    // Mode 4 says who has the three-bit indices.
    let line_first = mode.line.1.len() <= mode.alone.1.len();
    if mode.number == 4 {
        bits.put(u32::from(!line_first), 1);
    }
    for c in 0..3 {
        bits.put(line.ends[0][c], mode.line.0);
        bits.put(line.ends[1][c], mode.line.0);
    }
    bits.put(alone.ends[0][0], mode.alone.0);
    bits.put(alone.ends[1][0], mode.alone.0);
    // The two-bit indices come first.
    if line_first {
        bits.indices(&line.index, mode.line.1);
        bits.indices(&alone.index, mode.alone.1);
    } else {
        bits.indices(&alone.index, mode.alone.1);
        bits.indices(&line.index, mode.line.1);
    }
    debug_assert_eq!(bits.1, 128);
    bits.0.to_le_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoded(block: &[u8; 16]) -> [[u8; 4]; 16] {
        let mut out = [0u8; 64];
        bcdec_rs::bc7(block, &mut out, 16);
        core::array::from_fn(|i| core::array::from_fn(|c| out[i * 4 + c]))
    }

    fn error(a: &[[u8; 4]; 16], b: &[[u8; 4]; 16]) -> u32 {
        let both = a.as_flattened().iter().zip(b.as_flattened());
        both.map(|(a, b)| u32::from(a.abs_diff(*b)).pow(2)).sum()
    }

    /// The error each block was chosen for is the one another decoder sees,
    /// whichever mode and rotation it took.
    #[test]
    fn a_decoder_that_knows_nothing_of_this_reads_every_mode() {
        let mut seen = [0u32; 8];
        let mut turns = [0u32; 4];
        let mut v = 7u32;
        let mut next = |m: u32| {
            v = v.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (v >> 16) % m
        };
        for round in 0..3000u32 {
            // Channels with a slope of their own, some flat, some noise.
            let of: [(u32, u32, u32, u32); 4] = core::array::from_fn(|_| {
                (
                    next(200),
                    next(18),
                    next(18),
                    [0, 0, 4, 40][next(4) as usize],
                )
            });
            let block: [[u8; 4]; 16] = core::array::from_fn(|i| {
                let (x, y) = (i as u32 % 4, i as u32 / 4);
                of.map(|(at, dx, dy, n)| {
                    let noise = if n == 0 { 0 } else { next(n) };
                    (at + dx * x + dy * y + noise).min(255) as u8
                })
            });
            let block = if round % 2 == 0 {
                block.map(|[r, g, b, _]| [r, g, b, 255])
            } else {
                block
            };
            let coded = encode_block(&block);
            let mode = coded[0].trailing_zeros();
            seen[mode as usize] += 1;
            if mode != 6 {
                turns[(u16::from_le_bytes([coded[0], coded[1]]) >> (mode + 1) & 3) as usize] += 1;
            }
            let (worst, alone) = super::super::bc::bc7_mode6(&block);
            let got = error(&block, &decoded(&coded));
            assert_eq!(error(&block, &decoded(&alone)), worst, "{block:?}");
            assert!(got <= worst, "{got} over {worst}: {block:?}");
            assert_eq!(coded, encode_block(&block));
        }
        assert!(seen[4] > 50 && seen[5] > 50 && seen[6] > 50, "{seen:?}");
        assert!(turns.iter().all(|n| *n > 20), "{turns:?}");
    }

    /// Two channels that rise and one that doesn't follow: a line through the
    /// three loses it, a ramp of its own doesn't.
    #[test]
    fn a_channel_that_goes_its_own_way_is_kept() {
        let rough = [30u8, 200, 90, 250];
        let block: [[u8; 4]; 16] = core::array::from_fn(|i| {
            let (x, y) = (i % 4, i / 4);
            [40 + 16 * x as u8, rough[y], 0, 255]
        });
        let (mode6, _) = super::super::bc::bc7_mode6(&block);
        let got = error(&block, &decoded(&encode_block(&block)));
        assert!(got * 8 < mode6, "{got} against {mode6}");
    }
}
