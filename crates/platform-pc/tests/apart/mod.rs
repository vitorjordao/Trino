//! How far two pictures are apart, and whether the edges of their triangles
//! explain it.

#![allow(dead_code)]

/// Pixels of a 480 × 270 frame that may go to the other side of an edge on
/// Metal (0.05 %; CI's Mac: 89 bytes, some 30 pixels).
pub const METAL_EDGE_PIXELS: usize = 64;

/// How far two pictures of one size are apart.
pub struct Apart {
    pub bytes: usize,
    pub pixels: usize,
    /// The pixels more than rounding (1/255) apart.
    pub far: usize,
    pub worst: u8,
    /// The pixels no edge explains, `(x, y, want, got)`: further from `want`
    /// than `want` changes, in that channel, over the pixel and its eight
    /// neighbors (1/255 is rounding).
    pub inside: Vec<(usize, usize, [u8; 4], [u8; 4])>,
}

impl Apart {
    pub fn of(want: &[u8], got: &[u8], width: usize) -> Apart {
        assert_eq!(want.len(), got.len());
        let (want, got) = (want.as_chunks::<4>().0, got.as_chunks::<4>().0);
        let height = want.len() / width;
        let mut apart = Apart {
            bytes: 0,
            pixels: 0,
            far: 0,
            worst: 0,
            inside: Vec::new(),
        };
        for (i, (a, b)) in want.iter().zip(got).enumerate() {
            if a == b {
                continue;
            }
            let (x, y) = (i % width, i / width);
            let (mut edge, mut far) = (true, false);
            for c in 0..4 {
                let off = a[c].abs_diff(b[c]);
                let near = (y.saturating_sub(1)..=(y + 1).min(height - 1)).flat_map(|v| {
                    (x.saturating_sub(1)..=(x + 1).min(width - 1)).map(move |u| v * width + u)
                });
                let (lo, hi) = near.fold((255, 0), |(lo, hi), k| {
                    (want[k][c].min(lo), want[k][c].max(hi))
                });
                far |= off > 1;
                edge &= off <= (hi - lo).max(1);
                apart.bytes += usize::from(off > 0);
                apart.worst = apart.worst.max(off);
            }
            apart.pixels += 1;
            apart.far += usize::from(far);
            if !edge {
                apart.inside.push((x, y, *a, *b));
            }
        }
        apart
    }

    /// The same picture, but for a few pixels an edge explains: two paths that
    /// place a corner with other roundings give one to its neighbor (llvmpipe
    /// 20: one of a frame's), and Metal more of them.
    pub fn same_but_edges(&self, adapter: &str) -> bool {
        let most = if adapter.contains("(Metal)") {
            METAL_EDGE_PIXELS
        } else {
            4
        };
        self.far <= most && self.inside.is_empty()
    }
}

impl std::fmt::Display for Apart {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(
            f,
            "{} pixels ({} bytes) differ, {} by more than rounding, by up to {}/255, {} of them on no \
             edge",
            self.pixels,
            self.bytes,
            self.far,
            self.worst,
            self.inside.len()
        )?;
        for (x, y, want, got) in self.inside.iter().take(8) {
            write!(f, "; ({x}, {y}) {want:?} -> {got:?}")?;
        }
        Ok(())
    }
}
