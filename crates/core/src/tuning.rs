//! Typed tuning tables (issue #184, ADR 0087): balance numbers written in a
//! RON file and compiled into the game as constants.
//!
//! `assets/shared/tuning/<name>.tuning.ron` declares its own types and the
//! tables that hold them; `cargo xtask tuning export` writes it as Rust: a
//! struct per type, one struct for the whole file, and its values as a
//! `const`. This module is what that code stands on:
//!
//! - [`Tuning`], what a generated table is: [`Tuning::BAKED`] are the
//!   constants, read with no cost on every target;
//! - [`Live`], the same table in a PC game that is running: a saved RON file
//!   changes it without a rebuild (`live = true` in the manifest). On the
//!   consoles and the Web it is empty and *is* the constants;
//! - [`fresh`], the compile-time check that the constants were generated from
//!   the RON file as it is now. It names the file and the first line that
//!   differs, and stops the build.
//!
//! ```text
//! TTUN blob (little endian)
//! 0   magic "TTUN"
//! 4   u32 format (TTUN_FORMAT)
//! 8   u32 schema: fnv1a of every table's name and fields, in order
//! 12  u32 the file's `version`
//! 16  u32 payload bytes, then the payload: the values in declaration order,
//!     no padding. Bool u8, I32 i32, F32 f32, Vec2/Vec3 f32s, Color 4 bytes,
//!     Text u32 length + UTF-8, a list its elements, a struct its fields.
//! ```
//!
//! **A blob is taken whole or not at all.** One written for other fields
//! (another `schema`), cut short, with bytes to spare or with a value that is
//! not one of its type is refused, and the game keeps what it had.

use crate::{BlobId, Color, Platform, Vec2, Vec3};

pub const TTUN_MAGIC: &[u8; 4] = b"TTUN";
/// The blob layout's version (not the table's own `version`).
pub const TTUN_FORMAT: u32 = 1;
/// Bytes before the payload.
pub const TTUN_HEADER: usize = 20;

/// A generated table (`cargo xtask tuning export` writes the impl).
pub trait Tuning: Copy + 'static {
    /// The logical path, `tuning/<name>`.
    const NAME: &'static str;
    /// The file's `version` when the constants were generated.
    const VERSION: u32;
    /// The fields' hash a blob must carry.
    const SCHEMA: u32;
    /// The constants.
    const BAKED: &'static Self;
    /// The values of a blob's payload, in declaration order.
    fn read(r: &mut TuningReader<'static>) -> Option<Self>;
}

/// Why a blob was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TuningError {
    /// Not a `TTUN` blob of this engine's format.
    Format,
    /// Written for a table with other fields than this program's.
    Schema,
    /// Cut short, too long, or a value that is not one of its type.
    Damaged,
}

impl TuningError {
    pub const fn message(self) -> &'static str {
        match self {
            TuningError::Format => "not a tuning table of this engine",
            TuningError::Schema => "its fields are not the ones this program was built with",
            TuningError::Damaged => "the data is damaged",
        }
    }
}

/// Reads a payload's values in order. Never panics: past the end, or on a
/// value that is not one of the type, every getter is `None`.
#[derive(Clone, Debug)]
pub struct TuningReader<'a> {
    rest: &'a [u8],
}

impl<'a> TuningReader<'a> {
    /// The table version and the payload of `blob`, when it was written for
    /// `schema`.
    pub fn open(blob: &'a [u8], schema: u32) -> Result<(u32, TuningReader<'a>), TuningError> {
        let word = |at: usize| -> Option<u32> {
            Some(u32::from_le_bytes(*blob.get(at..)?.first_chunk()?))
        };
        if blob.get(..4) != Some(TTUN_MAGIC) || word(4) != Some(TTUN_FORMAT) {
            return Err(TuningError::Format);
        }
        let (Some(theirs), Some(version), Some(len)) = (word(8), word(12), word(16)) else {
            return Err(TuningError::Damaged);
        };
        if theirs != schema {
            return Err(TuningError::Schema);
        }
        let rest = &blob[TTUN_HEADER..];
        if rest.len() != len as usize {
            return Err(TuningError::Damaged);
        }
        Ok((version, TuningReader { rest }))
    }

    /// Whether every byte was read.
    pub fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }

    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.rest.split_first_chunk::<N>()?;
        self.rest = rest;
        Some(*head)
    }

    pub fn bool(&mut self) -> Option<bool> {
        match self.take::<1>()? {
            [0] => Some(false),
            [1] => Some(true),
            _ => None,
        }
    }

    pub fn i32(&mut self) -> Option<i32> {
        self.take().map(i32::from_le_bytes)
    }

    pub fn f32(&mut self) -> Option<f32> {
        self.take()
            .map(f32::from_le_bytes)
            .filter(|v| v.is_finite())
    }

    pub fn vec2(&mut self) -> Option<Vec2> {
        Some(Vec2::new(self.f32()?, self.f32()?))
    }

    pub fn vec3(&mut self) -> Option<Vec3> {
        Some(Vec3::new(self.f32()?, self.f32()?, self.f32()?))
    }

    pub fn color(&mut self) -> Option<Color> {
        self.take().map(|[r, g, b, a]| Color::rgba(r, g, b, a))
    }

    pub fn text(&mut self) -> Option<&'a str> {
        let len = u32::from_le_bytes(self.take()?) as usize;
        let bytes = self.rest.get(..len)?;
        self.rest = &self.rest[len..];
        core::str::from_utf8(bytes).ok()
    }

    /// `N` elements read by `one`.
    pub fn list<T: Copy, const N: usize>(
        &mut self,
        mut one: impl FnMut(&mut Self) -> Option<T>,
    ) -> Option<[T; N]> {
        let mut out = [one(self)?; N];
        for slot in out.iter_mut().skip(1) {
            *slot = one(self)?;
        }
        Some(out)
    }
}

/// The table `blob` holds and its version, or why it is refused.
pub fn parse<T: Tuning>(blob: &'static [u8]) -> Result<(u32, T), TuningError> {
    let (version, mut r) = TuningReader::open(blob, T::SCHEMA)?;
    match T::read(&mut r) {
        Some(value) if r.is_empty() => Ok((version, value)),
        _ => Err(TuningError::Damaged),
    }
}

/// A table a running PC game can have changed under it: keep one in the
/// game's state, call [`refresh`](Live::refresh) at the top of the update and
/// read the fields through it (`self.tuning.hero.speed`).
///
/// It starts as [`Tuning::BAKED`]. On the PC it follows the blob
/// `tuning/<name>`, which the asset watcher bakes again when the RON file is
/// saved. A blob that doesn't fit this program is refused with one line in
/// the log, and the values stay as they were.
///
/// On the N64, the 3DS and the Web it holds nothing and reads the constants.
#[derive(Clone, Copy, Debug)]
pub struct Live<T: Tuning> {
    #[cfg(not(any(target_os = "none", target_os = "horizon", target_arch = "wasm32")))]
    now: LiveNow<T>,
    #[cfg(any(target_os = "none", target_os = "horizon", target_arch = "wasm32"))]
    now: core::marker::PhantomData<T>,
}

#[cfg(not(any(target_os = "none", target_os = "horizon", target_arch = "wasm32")))]
#[derive(Clone, Copy, Debug)]
struct LiveNow<T> {
    value: T,
    version: u32,
    /// The blob last looked at, taken or refused.
    seen: Option<&'static [u8]>,
}

#[cfg(not(any(target_os = "none", target_os = "horizon", target_arch = "wasm32")))]
impl<T: Tuning> Live<T> {
    pub const fn new() -> Live<T> {
        Live {
            now: LiveNow {
                value: *T::BAKED,
                version: T::VERSION,
                seen: None,
            },
        }
    }

    /// Take the table's blob if it is a new one; whether the values may have
    /// changed. Costs a lookup when nothing did.
    pub fn refresh(&mut self, platform: &dyn Platform) -> bool {
        let Some(blob) = platform.blob(BlobId::from_path(T::NAME)) else {
            return false;
        };
        // Blobs live as long as the program, so a new one has another address.
        if self.now.seen.is_some_and(|b| core::ptr::eq(b, blob)) {
            return false;
        }
        self.now.seen = Some(blob);
        match parse::<T>(blob) {
            Ok((version, value)) => {
                self.now.value = value;
                self.now.version = version;
                true
            }
            Err(e) => {
                let mut line = crate::text::TextBuf::<192>::new();
                let _ = core::fmt::Write::write_fmt(
                    &mut line,
                    format_args!(
                        "TRINO_TUNING: {} refused ({}): the values stay as they were",
                        T::NAME,
                        e.message()
                    ),
                );
                platform.log(line.as_str());
                false
            }
        }
    }

    /// The `version` of the values in use.
    pub fn version(&self) -> u32 {
        self.now.version
    }
}

#[cfg(any(target_os = "none", target_os = "horizon", target_arch = "wasm32"))]
impl<T: Tuning> Live<T> {
    pub const fn new() -> Live<T> {
        Live {
            now: core::marker::PhantomData,
        }
    }

    /// Nothing to take here: the constants are the table.
    pub fn refresh(&mut self, _: &dyn Platform) -> bool {
        false
    }

    pub fn version(&self) -> u32 {
        T::VERSION
    }
}

impl<T: Tuning> Default for Live<T> {
    fn default() -> Live<T> {
        Live::new()
    }
}

impl<T: Tuning> core::ops::Deref for Live<T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &T {
        #[cfg(not(any(target_os = "none", target_os = "horizon", target_arch = "wasm32")))]
        return &self.now.value;
        #[cfg(any(target_os = "none", target_os = "horizon", target_arch = "wasm32"))]
        return T::BAKED;
    }
}

/// One line of a RON file, as [`fresh`] compares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    /// fnv1a of what the line says: no spaces and no `//` comment.
    pub hash: u32,
    /// It says something.
    pub any: bool,
    /// Where the next line starts.
    pub next: usize,
    /// It ends inside a string.
    pub in_string: bool,
}

/// Read the line of `text` that starts at `at`.
pub const fn line(text: &[u8], at: usize, in_string: bool) -> Line {
    let mut l = Line {
        hash: 0x811c_9dc5,
        any: false,
        next: at,
        in_string,
    };
    let mut comment = false;
    while l.next < text.len() {
        let c = text[l.next];
        l.next += 1;
        if c == b'\n' {
            break;
        }
        if comment || c == b'\r' {
            continue;
        }
        let mut escaped = false;
        if l.in_string {
            escaped = c == b'\\' && l.next < text.len() && text[l.next] != b'\n';
            l.in_string = c != b'"';
        } else if c == b'/' && l.next < text.len() && text[l.next] == b'/' {
            comment = true;
            continue;
        } else if c == b' ' || c == b'\t' {
            continue;
        } else {
            l.in_string = c == b'"';
        }
        l.hash = (l.hash ^ c as u32).wrapping_mul(0x0100_0193);
        l.any = true;
        if escaped {
            l.hash = (l.hash ^ text[l.next] as u32).wrapping_mul(0x0100_0193);
            l.next += 1;
        }
    }
    l
}

/// Stop the build when `text` (the RON file at `path`, as it is now) is not
/// what the constants were generated from: `lines` has the [`line`] hash of
/// each line that said something. Comments and spacing may change freely.
///
/// Generated code calls it in a `const`, so it costs nothing at run time.
#[track_caller]
pub const fn fresh(text: &[u8], path: &str, lines: &[u32]) {
    let (mut at, mut number, mut known, mut in_string) = (0, 0, 0, false);
    while at < text.len() {
        let l = line(text, at, in_string);
        number += 1;
        if l.any {
            if known == lines.len() || lines[known] != l.hash {
                stale(path, number);
            }
            known += 1;
        }
        at = l.next;
        in_string = l.in_string;
    }
    if known != lines.len() {
        stale(path, number);
    }
}

#[track_caller]
const fn stale(path: &str, number: usize) -> ! {
    const WHY: &str = ": this line is not the one the constants were generated from. Run \
                       `cargo xtask tuning export` (it checks the file first)";
    const fn push(out: &mut [u8; 512], at: usize, s: &[u8]) -> usize {
        let mut i = 0;
        while i < s.len() && at + i < out.len() {
            out[at + i] = s[i];
            i += 1;
        }
        at + i
    }
    let mut digits = [0u8; 20];
    let mut first = digits.len();
    let mut n = number;
    loop {
        first -= 1;
        digits[first] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    let mut out = [0u8; 512];
    let mut len = push(&mut out, 0, path.as_bytes());
    len = push(&mut out, len, b":");
    len = push(&mut out, len, digits.split_at(first).1);
    len = push(&mut out, len, WHY.as_bytes());
    match core::str::from_utf8(out.split_at(len).0) {
        Ok(message) => panic!("{}", message),
        // A path cut in the middle of a character.
        Err(_) => panic!("a tuning file changed: run `cargo xtask tuning export`"),
    }
}
