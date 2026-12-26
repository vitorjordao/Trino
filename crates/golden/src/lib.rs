//! Golden images: a picture compared with a PNG committed in the project,
//! within a [`Tolerance`], and rewritten on purpose with `TRINO_BLESS=1`.
//!
//! The goldens of a project live in `tests/golden/<platform>/<name>.png`.
//! A picture that is too far from its golden leaves two files beside it, in
//! `actual/`: `<name>.png` (what was drawn) and `<name>.diff.png` (where it
//! differs: red is another color, yellow a small step).
//!
//! `cargo xtask test n64|3ds|web` compares the emulators' and browsers'
//! frames with it; a game's own tests reach it as `trino_runner_pc::golden`
//! (feature `golden`).

use std::io::Write as _;
use std::path::{Path, PathBuf};

/// `TRINO_BLESS=1`: write the goldens instead of comparing.
pub const BLESS_ENV: &str = "TRINO_BLESS";
/// A file that gets a line per golden compared, written or skipped (see
/// [`log`]): how `cargo xtask test pc` knows that `[test] pc_goldens` ran.
pub const LOG_ENV: &str = "TRINO_GOLDEN_LOG";

/// A channel difference above this is a different color, not a rounding or
/// edge-coverage step.
pub const FAR: u8 = 32;

/// A picture to compare: RGBA8, rows top to bottom.
pub trait Picture {
    fn size(&self) -> (u32, u32);
    fn rgba(&self) -> &[u8];
}

impl Picture for (u32, u32, Vec<u8>) {
    fn size(&self) -> (u32, u32) {
        (self.0, self.1)
    }
    fn rgba(&self) -> &[u8] {
        &self.2
    }
}

/// How far a picture may be from its golden. Alpha is only compared by
/// [`Tolerance::EXACT`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tolerance {
    /// The mean over the pixels of their largest channel difference (0..=255).
    pub mean: f32,
    /// The share of pixels (0..=1) with a channel more than [`FAR`] apart.
    pub far: f32,
}

impl Tolerance {
    /// Every byte equal: only where the picture never depends on the machine.
    pub const EXACT: Tolerance = Tolerance {
        mean: 0.0,
        far: 0.0,
    };
    /// Between two GPUs' drivers: rounding steps, and one pixel in a thousand
    /// at the edges. Something smaller than that (77 pixels of 320x240) can
    /// change unseen: tighten it where the picture under test is small.
    pub const DRIVERS: Tolerance = Tolerance {
        mean: 1.0,
        far: 0.001,
    };
}

/// Where a project's goldens are and how they are compared.
#[derive(Clone, Debug)]
pub struct Goldens {
    dir: PathBuf,
    platform: String,
    tolerance: Tolerance,
    bless: bool,
}

/// A picture that passed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    /// Within the tolerance, at this distance ([`distance`]).
    Matches { mean: f32, far: f32 },
    /// Written as the new golden.
    Blessed,
}

/// Why a picture didn't pass, in words for whoever reads the test's output
/// (`Debug` prints the same, so an `unwrap` stays readable).
#[derive(Clone, PartialEq, Eq)]
pub struct Mismatch(String);

impl std::fmt::Display for Mismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::fmt::Debug for Mismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Mismatch {}
impl From<String> for Mismatch {
    fn from(s: String) -> Self {
        Mismatch(s)
    }
}

impl Goldens {
    /// `<root>/tests/golden/<platform>/`, within [`Tolerance::DRIVERS`],
    /// rewritten when [`bless_requested`].
    pub fn new(root: impl AsRef<Path>, platform: &str) -> Goldens {
        Goldens {
            dir: root.as_ref().join("tests").join("golden").join(platform),
            platform: platform.to_string(),
            tolerance: Tolerance::DRIVERS,
            bless: bless_requested(),
        }
    }

    pub fn tolerance(mut self, tolerance: Tolerance) -> Goldens {
        self.tolerance = tolerance;
        self
    }

    /// Write instead of comparing, whatever the environment says.
    pub fn bless(mut self, on: bool) -> Goldens {
        self.bless = on;
        self
    }

    /// The committed file of `name`.
    pub fn path(&self, name: &str) -> PathBuf {
        file(self.dir.clone(), name, "png")
    }

    /// Where the picture that didn't pass goes.
    pub fn actual_path(&self, name: &str) -> PathBuf {
        file(self.dir.join("actual"), name, "png")
    }

    /// Where the picture of the difference goes.
    pub fn diff_path(&self, name: &str) -> PathBuf {
        file(self.dir.join("actual"), name, "diff.png")
    }

    /// Compare `picture` with the golden `name`, or write it when blessing.
    pub fn check(&self, name: &str, picture: &impl Picture) -> Result<Outcome, Mismatch> {
        let (w, h) = picture.size();
        let rgba = picture.rgba();
        if rgba.len() as u64 != w as u64 * h as u64 * 4 || rgba.is_empty() {
            return Err(Mismatch(format!(
                "golden `{name}`: {} bytes are not a {w}x{h} RGBA picture",
                rgba.len()
            )));
        }
        let path = self.path(name);
        let (actual, diff) = (self.actual_path(name), self.diff_path(name));
        // What an earlier failure left would pass for this run's.
        let _ = std::fs::remove_file(&actual);
        let _ = std::fs::remove_file(&diff);
        let id = format!("{}/{name}", self.platform);
        if self.bless {
            write_png(&path, w, h, rgba)?;
            log(&format!("blessed {id}"));
            return Ok(Outcome::Blessed);
        }
        log(&format!("compared {id}"));
        if !path.exists() {
            write_png(&actual, w, h, rgba)?;
            return Err(Mismatch(format!(
                "golden `{name}` is missing: {}\n  \
                 this run's picture: {}\n  \
                 if it is right, run with --bless ({BLESS_ENV}=1) once and commit the golden",
                path.display(),
                actual.display()
            )));
        }
        let (gw, gh, golden) = read_png(&path)?;
        if (gw, gh) != (w, h) {
            write_png(&actual, w, h, rgba)?;
            return Err(Mismatch(format!(
                "golden `{name}` differs in size: {w}x{h} drawn, {gw}x{gh} in {}\n  \
                 new picture: {}\n  {HINT}",
                path.display(),
                actual.display()
            )));
        }
        let (mean, far) = distance(rgba, &golden);
        let limit = self.tolerance;
        let passes = if limit == Tolerance::EXACT {
            rgba == golden
        } else {
            mean <= limit.mean && far <= limit.far
        };
        if passes {
            return Ok(Outcome::Matches { mean, far });
        }
        write_png(&actual, w, h, rgba)?;
        write_png(&diff, w, h, &diff_picture(rgba, &golden))?;
        let differ = rgba
            .chunks(4)
            .zip(golden.chunks(4))
            .filter(|(a, b)| a != b)
            .count();
        Err(Mismatch(format!(
            "golden `{name}` differs ({differ} of {} pixels): {}\n  \
             mean difference {mean:.3} (limit {}), {:.3}% of pixels far off (limit {:.3}%); {}\n  \
             new picture: {}\n  \
             difference:  {} (red: another color, yellow: a small step)\n  {HINT}",
            w as u64 * h as u64,
            path.display(),
            limit.mean,
            far * 100.0,
            limit.far * 100.0,
            worst(rgba, &golden, w),
            actual.display(),
            diff.display(),
        )))
    }
}

/// `<dir>/<name>.<ending>`, part by part: a message on Windows doesn't mix
/// the two separators.
fn file(dir: PathBuf, name: &str, ending: &str) -> PathBuf {
    dir.join(format!("{name}.{ending}").split('/').collect::<PathBuf>())
}

const HINT: &str = "if the change is meant, look at the new picture, then run with --bless \
                    (TRINO_BLESS=1) and commit it";

/// Whether `TRINO_BLESS` asks for new goldens (set, and neither empty nor `0`).
pub fn bless_requested() -> bool {
    asks(std::env::var_os(BLESS_ENV).as_deref())
}

fn asks(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|v| !v.is_empty() && v != "0")
}

/// Add a line to the file `TRINO_GOLDEN_LOG` names, if any: `compared
/// pc/start`, `blessed pc/start`, `skipped <why>`.
pub fn log(line: &str) {
    let Some(path) = std::env::var_os(LOG_ENV) else {
        return;
    };
    // One write per line: tests run on several threads and processes.
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut f| f.write_all(format!("{line}\n").as_bytes()));
    if let Err(e) = written {
        eprintln!("{LOG_ENV} {}: {e}", Path::new(&path).display());
    }
}

/// How far two pictures of one size are apart: mean of the per-pixel largest
/// channel difference, and the fraction of pixels differing by more than
/// [`FAR`]. Alpha doesn't count.
pub fn distance(a: &[u8], b: &[u8]) -> (f32, f32) {
    assert_eq!(a.len(), b.len(), "two pictures of one size");
    let (mut sum, mut far, mut n) = (0u64, 0u64, 0u64);
    for (a, b) in a.chunks(4).zip(b.chunks(4)) {
        let d = step(a, b);
        sum += d as u64;
        far += (d > FAR) as u64;
        n += 1;
    }
    let n = n.max(1) as f64;
    ((sum as f64 / n) as f32, (far as f64 / n) as f32)
}

/// The largest channel difference of two pixels.
fn step(a: &[u8], b: &[u8]) -> u8 {
    (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0)
}

/// The pixel that is furthest off, for the message.
fn worst(a: &[u8], b: &[u8], w: u32) -> String {
    let mut at = (0, 0u8);
    for (i, (a, b)) in a.chunks(4).zip(b.chunks(4)).enumerate() {
        let d = step(a, b);
        if d > at.1 {
            at = (i, d);
        }
    }
    let (i, d) = at;
    if d == 0 {
        return "only alpha differs".into();
    }
    format!(
        "the worst at x {} y {}: {:?} drawn, {:?} in the golden",
        i % w as usize,
        i / w as usize,
        &a[i * 4..i * 4 + 3],
        &b[i * 4..i * 4 + 3]
    )
}

/// The golden in dark gray, with the pixels that differ in color over it:
/// red above [`FAR`], yellow below.
fn diff_picture(a: &[u8], golden: &[u8]) -> Vec<u8> {
    a.chunks(4)
        .zip(golden.chunks(4))
        .flat_map(|(a, g)| {
            if a == g {
                let gray = ((g[0] as u32 + g[1] as u32 + g[2] as u32) / 12) as u8;
                [gray, gray, gray, 255]
            } else if step(a, g) > FAR {
                [255, 32, 32, 255]
            } else {
                [230, 200, 0, 255]
            }
        })
        .collect()
}

/// Write an RGBA8 picture, with its folder.
pub fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
    let at = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| at(&e))?;
    }
    let file = std::fs::File::create(path).map_err(|e| at(&e))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| at(&e))?;
    writer.write_image_data(rgba).map_err(|e| at(&e))?;
    writer.finish().map_err(|e| at(&e))
}

/// Read a PNG as RGBA8, whatever its own form: a golden that went through an
/// optimizer comes back as RGB, gray or a palette.
pub fn read_png(path: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    let at = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let file = std::fs::File::open(path).map_err(|e| at(&e))?;
    let mut dec = png::Decoder::new(std::io::BufReader::new(file));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().map_err(|e| at(&e))?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| at(&"too large"))?;
    let mut buf = vec![0; size];
    let info = reader.next_frame(&mut buf).map_err(|e| at(&e))?;
    buf.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf
            .chunks(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|&v| [v, v, v, 255]).collect(),
        png::ColorType::GrayscaleAlpha => buf
            .chunks(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Indexed => return Err(at(&"a palette that did not expand")),
    };
    Ok((info.width, info.height, rgba))
}

#[cfg(test)]
mod tests {
    use super::asks;

    #[test]
    fn an_empty_switch_or_a_zero_does_not_bless() {
        assert!(asks(Some("1".as_ref())));
        for off in [None, Some("".as_ref()), Some("0".as_ref())] {
            assert!(!asks(off), "{off:?}");
        }
    }
}
