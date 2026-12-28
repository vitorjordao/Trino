//! Typed game data on scene nodes (`props`, issue #174, ADR 0053).
//!
//! A scene entity can carry a `kind` and typed fields (`speed: F32(1.1)`,
//! `target: Entity("door")`) that the game reads at run time. The bake writes
//! them as one **props section**, apart from the nodes, so a scene without
//! any costs nothing and [`SceneNode`](crate::SceneNode) keeps its size. The
//! same bytes ride in a TSCN blob ([`BakedScene::props`](crate::scene::BakedScene::props))
//! and in the Rust a `no_std` game exports (`cargo xtask scene export`), and
//! one reader ([`PropsSection`], [`Props`]) serves both. Data only: no
//! behaviour, no scheduler (ADR 0049's option C is still not built).
//!
//! ```text
//! header   u32 entries, u32 fields, u32 words, u32 pool bytes
//! entries  entries x 20: u32 node, kind (u32 pool offset, u32 length; the
//!          length's top bit: disabled), u32 first field, u32 field count
//!          (ascending by node; a node's blocks one after another, in order)
//! fields   fields x 20:  u32 key offset, u16 key length, u8 tag, u8 last,
//!          u32 a, u32 b, u32 c
//! words    u32 x words:  the elements of the lists, the keys of the curves
//! pool     UTF-8 bytes:  kinds, keys and text values
//! ```
//!
//! A node may have **several blocks** (issue #325, ADR 0097): an entry each,
//! in the order of the file. [`PropsSection::props`] is the first,
//! [`PropsSection::blocks`] all of them and [`PropsSection::block`] one by its
//! kind and which of that kind it is. A disabled block is there like the
//! others and says so ([`Props::enabled`]): what that means is the game's.
//!
//! Tag `0..=13` is one value ([`PropKind`]); `0x80 | kind` is a list of that
//! kind. A scalar keeps its value in `a` (`b`, `c`): `i32`, `f32` bits,
//! bool (0 or 1), text (pool offset, length), `Vec2` (`a`, `b`), `Vec3`
//! (`a`, `b`, `c`), color (`r, g, b, a` bytes), asset id
//! ([`asset_id`](crate::asset_id) of the logical path), entity (the node's
//! index, [`NO_NODE`] when unset). A list keeps (first word, count) in `a`
//! and `b`; each element takes [`PropKind::words`] words in the list area.
//!
//! Tags from 9 up are issue #326's (ADR 0098). An enumeration is the index of
//! the value in the project's schema, and flags a bit for each. A reference to
//! a block is the index of its entry ([`NO_NODE`] when unset). A curve keeps
//! (first word, keys) in `a` and `b` and how it goes on in `c` (`pre`, `post`
//! as bytes: [`Wrap`]); a key is four `f32`s (time, value, in, out).
//! A **structure** is (first field, count): its fields are records of the same
//! table, after those of what holds it, so a block's records are its own, then
//! its structures' in the order they are met, then theirs. The last record of
//! each structure has `last` 1 (0 everywhere else), which is what lets the
//! validator know where one ends without a stack. An element of a list of
//! structures is the same two words.
//!
//! **The reader never panics and allocates nothing.** Every offset and count
//! comes from the file and is bounds-checked at the read (`get`, checked
//! arithmetic: the consoles' `usize` is 32 bits). An entry whose node is not
//! one of the scene's ([`PropsSection::for_nodes`]) is skipped, so
//! [`Props::node`] and [`Props::get_ref`] can always index the scene's nodes.
//! [`PropsSection::parse`] validates a whole section once, at load, and
//! [`PropsSection::parse_for`] also holds every node index and reference to
//! the scene's node count. A section that was not validated (the generated
//! code's, wrapped by the `const` [`PropsSection::new`]) reads as `None`
//! where it is damaged.
//!
//! **Validation is linear in the section's length.** It refuses what the
//! writer (`trino_scene::props::write_section`) never writes, which is what
//! keeps it linear on crafted bytes: the pool is UTF-8 as a whole (the
//! writer appends whole strings), so a string is two bounds and two char
//! boundaries however many fields share it; lists follow one another in
//! field order (as the curves) and fill the list area exactly (the writer appends each list
//! when it writes its field), so no two lists overlap; a block has at most
//! [`PROPS_MAX_FIELDS`] fields with distinct keys of at most
//! [`PROPS_MAX_NAME`] bytes. It also refuses a non-finite float, an empty
//! kind or key, and payload words a scalar does not use that are not zero.
//! The work is at most the section's length plus 2 559 steps per field
//! (the duplicate-key search; [`PropsSection::validation_steps`] counts it).
//!
//! A getter is strict about the type: `get_f32` of an `i32` field is `None`,
//! as is a missing key. When an unvalidated section holds a key twice, the
//! first wins (validation, `scene check` and the writer refuse duplicates).

use crate::curve::{CurveKey, Wrap, eval_with};
use crate::{Color, Vec2, Vec3};

/// Bytes of the section header.
pub const PROPS_HEADER: usize = 16;
/// Bytes of one entry (one node's `kind` and where its fields start).
pub const PROPS_ENTRY_BYTES: usize = 20;
/// Bytes of one field record.
pub const PROPS_FIELD_BYTES: usize = 20;
/// An entity reference with no target (`Entity("")` in the scene file).
pub const NO_NODE: u32 = u32::MAX;
/// Set in a field's tag when the value is a list.
pub const PROP_LIST: u8 = 0x80;
/// Longest kind or key, in bytes. The reader skips a longer one (a key
/// lookup costs at most this many bytes per field).
pub const PROPS_MAX_NAME: usize = 255;
/// Most fields one block may have (the validator's duplicate-key search
/// keeps one block's keys on the stack).
pub const PROPS_MAX_FIELDS: usize = 256;
/// Most structures one inside another, the outer one counted: what bounds a
/// game's walk of a validated section.
pub const PROPS_MAX_DEPTH: usize = 4;
/// Set in the length of an entry's kind when the block is disabled.
pub const PROPS_DISABLED: u32 = 1 << 31;

/// The type of a field (and of a list's elements).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PropKind {
    I32 = 0,
    F32 = 1,
    Bool = 2,
    Str = 3,
    Vec2 = 4,
    Vec3 = 5,
    Color = 6,
    /// A handle: [`asset_id`](crate::asset_id) of the asset's logical path.
    Asset = 7,
    /// The index of another node of the scene.
    Entity = 8,
    /// One of the values the schema lists: its index there.
    Enum = 9,
    /// Any of the values the schema lists: a bit for each.
    Flags = 10,
    /// Fields of its own ([`PropFields`]).
    Struct = 11,
    /// Another block of props ([`PropFields::get_block`]).
    Block = 12,
    /// A keyframe curve ([`PropCurve`]). No list has it as its element.
    Curve = 13,
}

impl PropKind {
    /// Every kind, in tag order.
    pub const ALL: [PropKind; 14] = [
        PropKind::I32,
        PropKind::F32,
        PropKind::Bool,
        PropKind::Str,
        PropKind::Vec2,
        PropKind::Vec3,
        PropKind::Color,
        PropKind::Asset,
        PropKind::Entity,
        PropKind::Enum,
        PropKind::Flags,
        PropKind::Struct,
        PropKind::Block,
        PropKind::Curve,
    ];

    pub const fn from_code(code: u8) -> Option<PropKind> {
        match code {
            0 => Some(PropKind::I32),
            1 => Some(PropKind::F32),
            2 => Some(PropKind::Bool),
            3 => Some(PropKind::Str),
            4 => Some(PropKind::Vec2),
            5 => Some(PropKind::Vec3),
            6 => Some(PropKind::Color),
            7 => Some(PropKind::Asset),
            8 => Some(PropKind::Entity),
            9 => Some(PropKind::Enum),
            10 => Some(PropKind::Flags),
            11 => Some(PropKind::Struct),
            12 => Some(PropKind::Block),
            13 => Some(PropKind::Curve),
            _ => None,
        }
    }

    /// The element type of a list's tag.
    const fn of_list(code: u8) -> Option<PropKind> {
        match PropKind::from_code(code) {
            Some(PropKind::Curve) => None,
            kind => kind,
        }
    }

    /// Words one value takes: in a field's record, and in the list area as an
    /// element.
    pub const fn words(self) -> usize {
        match self {
            PropKind::Str | PropKind::Vec2 | PropKind::Struct => 2,
            PropKind::Vec3 | PropKind::Curve => 3,
            _ => 1,
        }
    }

    /// A name for messages and tools (`f32`, `entity`, ...).
    pub const fn label(self) -> &'static str {
        match self {
            PropKind::I32 => "i32",
            PropKind::F32 => "f32",
            PropKind::Bool => "bool",
            PropKind::Str => "text",
            PropKind::Vec2 => "vec2",
            PropKind::Vec3 => "vec3",
            PropKind::Color => "color",
            PropKind::Asset => "asset",
            PropKind::Entity => "entity",
            PropKind::Enum => "enum",
            PropKind::Flags => "flags",
            PropKind::Struct => "structure",
            PropKind::Block => "block",
            PropKind::Curve => "curve",
        }
    }
}

/// Why a section is refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PropsError {
    /// Shorter than its header says, or longer.
    Truncated,
    /// A kind, key or text lies outside the pool or is not UTF-8.
    BadString,
    /// Entries out of order, their fields not laid out one after another,
    /// an empty or too long kind, more than [`PROPS_MAX_FIELDS`] fields.
    BadEntry,
    /// An unknown tag, a bool that is not 0 or 1, a list outside the words
    /// or not right after the previous one, a non-finite float, an empty,
    /// too long or repeated key, a nonzero unused payload word, a structure
    /// that is not where the previous one ended or is over [`PROPS_MAX_DEPTH`]
    /// deep, a curve with no keys or whose times do not increase.
    BadField,
    /// A node index or a reference past the scene's nodes, or a reference to
    /// a block past the entries.
    BadRef,
}

#[inline]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn rd(d: &[u8], at: usize) -> Option<u32> {
    let b = d.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Words of a curve's key: time, value, in and out tangent.
const CURVE_KEY_WORDS: usize = 4;

const fn wrap(code: u8) -> Option<Wrap> {
    match code {
        0 => Some(Wrap::Clamp),
        1 => Some(Wrap::Loop),
        2 => Some(Wrap::PingPong),
        _ => None,
    }
}

/// The four header counts, as `usize`.
#[derive(Clone, Copy)]
struct Counts {
    entries: usize,
    fields: usize,
    words: usize,
    pool: usize,
}

impl Counts {
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn read(d: &[u8]) -> Option<Counts> {
        Some(Counts {
            entries: rd(d, 0)? as usize,
            fields: rd(d, 4)? as usize,
            words: rd(d, 8)? as usize,
            pool: rd(d, 12)? as usize,
        })
    }

    /// Byte offsets of (entries, fields, words, pool) and the total length.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn layout(self) -> Option<(usize, usize, usize, usize, usize)> {
        let entries = PROPS_HEADER;
        let fields = entries.checked_add(self.entries.checked_mul(PROPS_ENTRY_BYTES)?)?;
        let words = fields.checked_add(self.fields.checked_mul(PROPS_FIELD_BYTES)?)?;
        let pool = words.checked_add(self.words.checked_mul(4)?)?;
        let end = pool.checked_add(self.pool)?;
        Some((entries, fields, words, pool, end))
    }
}

/// A scene's props section: the typed data of the nodes that have any.
/// `Copy`: two words.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PropsSection<'a> {
    bytes: &'a [u8],
    /// Entity references at or past this are read as unset (the scene's
    /// node count; `u32::MAX` when not known).
    nodes: u32,
}

impl PropsSection<'static> {
    /// No node has props.
    pub const EMPTY: PropsSection<'static> = PropsSection {
        bytes: &[],
        nodes: u32::MAX,
    };
}

impl<'a> PropsSection<'a> {
    /// Wrap bytes **without validating them** (`const`: the generated code
    /// keeps its section in a `static`). Every read checks its bounds, so a
    /// damaged section answers `None`; [`parse`](Self::parse) says up front.
    pub const fn new(bytes: &'a [u8]) -> Self {
        PropsSection {
            bytes,
            nodes: u32::MAX,
        }
    }

    /// The same section for a scene of `nodes` nodes: an entity reference
    /// that names none of them reads as unset, so what [`get_ref`] and the
    /// lists' `entity` return can always index the scene's nodes, validated
    /// or not.
    ///
    /// [`get_ref`]: Props::get_ref
    pub const fn for_nodes(self, nodes: usize) -> Self {
        let n = if nodes > u32::MAX as usize {
            u32::MAX
        } else {
            nodes as u32
        };
        PropsSection { nodes: n, ..self }
    }

    /// The section's bytes.
    pub const fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    /// Validate a whole section (see the module docs).
    pub fn parse(bytes: &'a [u8]) -> Result<Self, PropsError> {
        Self::check(bytes, usize::MAX, &mut 0)
    }

    /// [`parse`](Self::parse), and every node index and entity reference
    /// must name one of the scene's `node_count` nodes.
    pub fn parse_for(bytes: &'a [u8], node_count: usize) -> Result<Self, PropsError> {
        Self::check(bytes, node_count, &mut 0)
    }

    /// [`parse_for`](Self::parse_for), and the work it did: pool bytes,
    /// entries, fields, list words, key bytes compared and keys moved by
    /// the duplicate search. Never more than `bytes.len() + 2559 * fields`
    /// (the tests hold crafted sections to that instead of a clock).
    #[doc(hidden)]
    pub fn validation_steps(bytes: &'a [u8], node_count: usize) -> (Result<(), PropsError>, u64) {
        let mut steps = 0;
        let r = Self::check(bytes, node_count, &mut steps).map(|_| ());
        (r, steps)
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn check(bytes: &'a [u8], node_count: usize, steps: &mut u64) -> Result<Self, PropsError> {
        let counts = Counts::read(bytes).ok_or(PropsError::Truncated)?;
        let (entries, fields, words, pool, end) = counts.layout().ok_or(PropsError::Truncated)?;
        if bytes.len() != end {
            return Err(PropsError::Truncated);
        }
        // The writer appends whole strings, so the pool is UTF-8 as a whole:
        // checked once, a string is then its bounds and two char boundaries
        // (`str::get`), however many fields point at it.
        *steps += counts.pool as u64;
        let pool = core::str::from_utf8(&bytes[pool..end]).map_err(|_| PropsError::BadString)?;
        let text = |off: u32, len: u32| -> Result<&'a str, PropsError> {
            let at = off as usize;
            let stop = at.checked_add(len as usize).ok_or(PropsError::BadString)?;
            pool.get(at..stop).ok_or(PropsError::BadString)
        };
        let name = |off: u32, len: u32, bad: PropsError| -> Result<&'a str, PropsError> {
            let s = text(off, len)?;
            if s.is_empty() || s.len() > PROPS_MAX_NAME {
                return Err(bad);
            }
            Ok(s)
        };
        let node_ok = |n: u32| n == NO_NODE || (n as usize) < node_count;
        let finite = |w: u32| f32::from_bits(w).is_finite();
        let word = |i: usize| rd(bytes, words + i * 4).ok_or(PropsError::Truncated);
        // One value of `kind` from its words: a text in the pool, a bool 0
        // or 1, a reference to a node, finite floats.
        let value = |kind: PropKind, w: [u32; 3]| -> Result<(), PropsError> {
            let ok = match kind {
                PropKind::Str => text(w[0], w[1]).is_ok(),
                PropKind::Bool => w[0] <= 1,
                PropKind::Entity => return node_ok(w[0]).then_some(()).ok_or(PropsError::BadRef),
                PropKind::F32 => finite(w[0]),
                PropKind::Vec2 => finite(w[0]) && finite(w[1]),
                PropKind::Vec3 => finite(w[0]) && finite(w[1]) && finite(w[2]),
                PropKind::Block if w[0] != NO_NODE && w[0] as usize >= counts.entries => {
                    return Err(PropsError::BadRef);
                }
                _ => true,
            };
            if ok {
                Ok(())
            } else if kind == PropKind::Str {
                Err(PropsError::BadString)
            } else {
                Err(PropsError::BadField)
            }
        };
        // Is field `k` the last of a structure?
        let last_of = |k: usize| -> Result<bool, PropsError> {
            let klen_tag = rd(bytes, fields + k * PROPS_FIELD_BYTES + 4);
            match klen_tag.ok_or(PropsError::Truncated)? >> 24 {
                0 => Ok(false),
                1 => Ok(true),
                _ => Err(PropsError::BadField),
            }
        };
        let mut next_field = 0usize;
        let mut next_word = 0usize;
        let mut prev: Option<u32> = None;
        // One block's keys, sorted, for the duplicate search.
        let mut keys: [&[u8]; PROPS_MAX_FIELDS] = [&[]; PROPS_MAX_FIELDS];
        for i in 0..counts.entries {
            *steps += 1;
            let at = entries + i * PROPS_ENTRY_BYTES;
            let r = |k: usize| rd(bytes, at + k * 4).ok_or(PropsError::Truncated);
            let (node, koff, klen, first, count) = (r(0)?, r(1)?, r(2)?, r(3)?, r(4)?);
            if prev.is_some_and(|p| node < p) || node == NO_NODE {
                return Err(PropsError::BadEntry);
            }
            if node_count != usize::MAX && (node as usize) >= node_count {
                return Err(PropsError::BadRef);
            }
            prev = Some(node);
            name(koff, klen & !PROPS_DISABLED, PropsError::BadEntry)?;
            let count = count as usize;
            if first as usize != next_field || count > PROPS_MAX_FIELDS {
                return Err(PropsError::BadEntry);
            }
            let stop = next_field + count;
            if stop > counts.fields {
                return Err(PropsError::BadEntry);
            }
            // Its structures' fields come after its own, one structure after
            // another as they are met: `free` is where the next one starts,
            // and `n` how many keys of the one being read came before.
            let mut free = stop;
            let mut claim =
                |first: u32, count: u32, steps: &mut u64| -> Result<usize, PropsError> {
                    let end = free
                        .checked_add(count as usize)
                        .ok_or(PropsError::BadField)?;
                    if first as usize != free
                        || count as usize > PROPS_MAX_FIELDS
                        || end > counts.fields
                    {
                        return Err(PropsError::BadField);
                    }
                    for k in free..end {
                        *steps += 1;
                        if last_of(k)? != (k + 1 == end) {
                            return Err(PropsError::BadField);
                        }
                    }
                    free = end;
                    Ok(free)
                };
            // (Records come level by level: `level` is where this one ends.)
            let mut n = 0usize;
            let mut j = next_field;
            let mut more = stop;
            let (mut level, mut depth) = (stop, 0);
            while j < more {
                *steps += 1;
                if j == level {
                    level = more;
                    depth += 1;
                    if depth > PROPS_MAX_DEPTH {
                        return Err(PropsError::BadField);
                    }
                }
                let at = fields + j * PROPS_FIELD_BYTES;
                let r = |k: usize| rd(bytes, at + k * 4).ok_or(PropsError::Truncated);
                let (koff, klen_tag) = (r(0)?, r(1)?);
                let (klen, tag) = (klen_tag & 0xffff, ((klen_tag >> 16) & 0xff) as u8);
                let last = klen_tag >> 24;
                // (A structure's were checked when it was met.)
                if j < stop && last != 0 {
                    return Err(PropsError::BadField);
                }
                let key = name(koff, klen, PropsError::BadField)?.as_bytes();
                // Insert the key among this block's sorted keys: a binary
                // search (at most 9 compares of at most 256 bytes) and a
                // shift (at most 255 moves) per field.
                let (mut lo, mut hi) = (0usize, n);
                while lo < hi {
                    let mid = lo + (hi - lo) / 2;
                    *steps += 1 + keys[mid].len().min(key.len()) as u64;
                    match keys[mid].cmp(key) {
                        core::cmp::Ordering::Equal => return Err(PropsError::BadField),
                        core::cmp::Ordering::Less => lo = mid + 1,
                        core::cmp::Ordering::Greater => hi = mid,
                    }
                }
                *steps += (n - lo) as u64;
                keys.copy_within(lo..n, lo + 1);
                keys[lo] = key;
                n += 1;
                j += 1;
                if last != 0 || j == stop {
                    n = 0;
                }
                let (a, b, c) = (r(2)?, r(3)?, r(4)?);
                if tag & PROP_LIST != 0 {
                    let kind = PropKind::of_list(tag & !PROP_LIST).ok_or(PropsError::BadField)?;
                    // Lists follow one another in field order (the writer
                    // appends a list as it writes its field): none overlaps.
                    let need = (b as usize)
                        .checked_mul(kind.words())
                        .and_then(|n| n.checked_add(next_word))
                        .ok_or(PropsError::BadField)?;
                    if a as usize != next_word || need > counts.words || c != 0 {
                        return Err(PropsError::BadField);
                    }
                    for e in 0..b as usize {
                        let base = next_word + e * kind.words();
                        *steps += kind.words() as u64;
                        let mut w = [0u32; 3];
                        for (k, slot) in w.iter_mut().enumerate().take(kind.words()) {
                            *slot = word(base + k)?;
                        }
                        value(kind, w)?;
                        if kind == PropKind::Struct {
                            more = claim(w[0], w[1], steps)?;
                        }
                    }
                    next_word = need;
                    continue;
                }
                let kind = PropKind::from_code(tag).ok_or(PropsError::BadField)?;
                if kind == PropKind::Curve {
                    let need = (b as usize)
                        .checked_mul(CURVE_KEY_WORDS)
                        .and_then(|n| n.checked_add(next_word))
                        .ok_or(PropsError::BadField)?;
                    let wraps = wrap(c as u8).is_some() && wrap((c >> 8) as u8).is_some();
                    if a as usize != next_word
                        || need > counts.words
                        || b == 0
                        || c >> 16 != 0
                        || !wraps
                    {
                        return Err(PropsError::BadField);
                    }
                    let mut before = f32::NEG_INFINITY;
                    while next_word < need {
                        *steps += CURVE_KEY_WORDS as u64;
                        let f = |k: usize| word(next_word + k).map(f32::from_bits);
                        let (time, value, slopes) = (f(0)?, f(1)?, [f(2)?, f(3)?]);
                        let sound = time.is_finite() && value.is_finite() && time > before;
                        if !sound || slopes.iter().any(|s| s.is_nan()) {
                            return Err(PropsError::BadField);
                        }
                        before = time;
                        next_word += CURVE_KEY_WORDS;
                    }
                    continue;
                }
                // The payload words a scalar does not use are zero.
                if (kind.words() < 2 && b != 0) || (kind.words() < 3 && c != 0) {
                    return Err(PropsError::BadField);
                }
                value(kind, [a, b, c])?;
                if kind == PropKind::Struct {
                    more = claim(a, b, steps)?;
                }
            }
            next_field = more;
        }
        if next_field != counts.fields {
            return Err(PropsError::BadEntry);
        }
        if next_word != counts.words {
            return Err(PropsError::BadField);
        }
        Ok(PropsSection::new(bytes).for_nodes(node_count))
    }

    /// How many blocks there are, of every node.
    pub fn len(&self) -> usize {
        self.counts().map_or(0, |c| c.entries)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The header's counts, when the bytes hold what they announce (a lying
    /// count must not make a loop longer than the data).
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn counts(&self) -> Option<Counts> {
        let c = Counts::read(self.bytes)?;
        let (.., end) = c.layout()?;
        (end <= self.bytes.len()).then_some(c)
    }

    /// A UTF-8 string of the pool.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn pool_str(&self, off: u32, len: u32) -> Option<&'a str> {
        let c = self.counts()?;
        let (.., pool, end) = c.layout()?;
        let at = pool.checked_add(off as usize)?;
        let stop = at.checked_add(len as usize)?;
        if stop > end {
            return None;
        }
        core::str::from_utf8(self.bytes.get(at..stop)?).ok()
    }

    /// The `i`th entry (entries ascend by node). `None` past the entries,
    /// for an entry whose node is not one of the scene's
    /// ([`for_nodes`](Self::for_nodes)) or whose kind is damaged.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn entry(&self, i: usize) -> Option<Props<'a>> {
        let c = self.counts()?;
        if i >= c.entries {
            return None;
        }
        let at = PROPS_HEADER.checked_add(i.checked_mul(PROPS_ENTRY_BYTES)?)?;
        let r = |k: usize| rd(self.bytes, at + k * 4);
        let (node, koff, klen, first, count) = (r(0)?, r(1)?, r(2)?, r(3)?, r(4)?);
        // A node the scene does not have (a damaged section): skipped, so
        // `Props::node` can always index the scene's nodes.
        node_ref(node, self.nodes)?;
        let enabled = klen & PROPS_DISABLED == 0;
        let klen = klen & !PROPS_DISABLED;
        if klen as usize > PROPS_MAX_NAME {
            return None;
        }
        Some(Props {
            fields: PropFields {
                sec: *self,
                first,
                count,
            },
            node,
            kind: self.pool_str(koff, klen)?,
            enabled,
        })
    }

    /// Every block, by node index and then in the order of its node (a
    /// damaged entry is skipped).
    pub fn iter(&self) -> impl Iterator<Item = Props<'a>> + '_ {
        (0..self.len()).filter_map(|i| self.entry(i))
    }

    /// The node entry `i` names, whatever else is wrong with it.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn node_at(&self, i: usize) -> Option<usize> {
        let at = PROPS_HEADER.checked_add(i.checked_mul(PROPS_ENTRY_BYTES)?)?;
        Some(rd(self.bytes, at)? as usize)
    }

    /// The first entry of node `node`, or where it would be. A binary search.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn first_of(&self, node: usize) -> usize {
        let (mut lo, mut hi) = (0usize, self.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.node_at(mid).is_some_and(|n| n < node) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    /// The props of node `node` (its index in the scene), `None` when it
    /// has none: its first block when it has several. A binary search: no
    /// allocation.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn props(&self, node: usize) -> Option<Props<'a>> {
        let i = self.first_of(node);
        (self.node_at(i)? == node).then(|| self.entry(i))?
    }

    /// Every block of node `node`, in the order of the file, the disabled
    /// ones too. No allocation.
    pub fn blocks(&self, node: usize) -> impl Iterator<Item = Props<'a>> + use<'a> {
        let sec = *self;
        (sec.first_of(node)..sec.len())
            .take_while(move |i| sec.node_at(*i) == Some(node))
            .filter_map(move |i| sec.entry(i))
    }

    /// The `nth` block (from 0) of `kind` of node `node`: the address an
    /// instance's override and a reference use.
    pub fn block(&self, node: usize, kind: &str, nth: usize) -> Option<Props<'a>> {
        self.blocks(node).filter(|p| p.kind() == kind).nth(nth)
    }

    /// The fields of a structure that field `at` holds. They lie after it: a
    /// section that says otherwise is damaged, and following it could go
    /// round for ever.
    fn group(&self, at: u32, first: u32, count: u32) -> Option<PropFields<'a>> {
        (count == 0 || first > at).then_some(PropFields {
            sec: *self,
            first,
            count,
        })
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn word(&self, i: usize) -> Option<u32> {
        let (_, _, words, ..) = self.counts()?.layout()?;
        rd(self.bytes, words.checked_add(i.checked_mul(4)?)?)
    }
}

/// One block of a node: its `kind`, and its typed fields, read by key with
/// what [`PropFields`] has (`p.get_f32("speed")`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Props<'a> {
    fields: PropFields<'a>,
    node: u32,
    kind: &'a str,
    enabled: bool,
}

impl<'a> core::ops::Deref for Props<'a> {
    type Target = PropFields<'a>;

    #[inline]
    fn deref(&self) -> &PropFields<'a> {
        &self.fields
    }
}

/// Typed fields read by key: a block's, or those of a structure in it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PropFields<'a> {
    sec: PropsSection<'a>,
    first: u32,
    count: u32,
}

/// One field's raw record.
#[derive(Clone, Copy)]
struct Raw<'a> {
    /// Its place in the section's table.
    at: u32,
    key: &'a str,
    tag: u8,
    a: u32,
    b: u32,
    c: u32,
}

impl<'a> Props<'a> {
    /// The node (its index in the scene) these props belong to: always
    /// below the section's node count ([`PropsSection::for_nodes`]; the
    /// `BakedScene` and `TscnView` readers and the exported `PROPS` set it),
    /// so `scene.node(p.node())` cannot go past the nodes, validated or not.
    pub fn node(&self) -> usize {
        self.node as usize
    }

    /// The authored `kind` (`"patrol"`, `"door"`): what the game switches on.
    pub fn kind(&self) -> &'a str {
        self.kind
    }

    /// `false` for a block the author switched off (`enabled: false`). The
    /// engine does nothing with it: the fields read the same.
    pub fn enabled(&self) -> bool {
        self.enabled
    }
}

impl<'a> PropFields<'a> {
    /// How many fields (never more than the section holds).
    pub fn len(&self) -> usize {
        let held = self
            .sec
            .counts()
            .map_or(0, |c| c.fields.saturating_sub(self.first as usize));
        (self.count as usize).min(held)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn raw(&self, i: usize) -> Option<Raw<'a>> {
        if i >= self.len() {
            return None;
        }
        let c = self.sec.counts()?;
        let (_, fields, ..) = c.layout()?;
        let slot = (self.first as usize).checked_add(i)?;
        let at = fields.checked_add(slot.checked_mul(PROPS_FIELD_BYTES)?)?;
        let r = |k: usize| rd(self.sec.bytes, at + k * 4);
        let klen_tag = r(1)?;
        // A key past the limit is damage: skipped before its UTF-8 is read,
        // so a lookup costs at most `PROPS_MAX_NAME` bytes per field.
        if (klen_tag & 0xffff) as usize > PROPS_MAX_NAME {
            return None;
        }
        Some(Raw {
            at: slot as u32,
            key: self.sec.pool_str(r(0)?, klen_tag & 0xffff)?,
            tag: ((klen_tag >> 16) & 0xff) as u8,
            a: r(2)?,
            b: r(3)?,
            c: r(4)?,
        })
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn find(&self, key: &str) -> Option<Raw<'a>> {
        (0..self.len())
            .filter_map(|i| self.raw(i))
            .find(|r| r.key == key)
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn value(&self, r: Raw<'a>) -> Option<PropValue<'a>> {
        if r.tag & PROP_LIST != 0 {
            return Some(PropValue::List(PropList {
                sec: self.sec,
                kind: PropKind::of_list(r.tag & !PROP_LIST)?,
                at: r.at,
                first: r.a,
                count: r.b,
            }));
        }
        Some(match PropKind::from_code(r.tag)? {
            PropKind::I32 => PropValue::I32(r.a as i32),
            PropKind::F32 => PropValue::F32(f32::from_bits(r.a)),
            PropKind::Bool => PropValue::Bool(r.a != 0),
            PropKind::Str => PropValue::Str(self.sec.pool_str(r.a, r.b)?),
            PropKind::Vec2 => PropValue::Vec2(Vec2::new(f32::from_bits(r.a), f32::from_bits(r.b))),
            PropKind::Vec3 => PropValue::Vec3(Vec3::new(
                f32::from_bits(r.a),
                f32::from_bits(r.b),
                f32::from_bits(r.c),
            )),
            PropKind::Color => {
                let [cr, cg, cb, ca] = r.a.to_le_bytes();
                PropValue::Color(Color::rgba(cr, cg, cb, ca))
            }
            PropKind::Asset => PropValue::Asset(r.a),
            PropKind::Entity => PropValue::Entity(node_ref(r.a, self.sec.nodes)),
            PropKind::Enum => PropValue::Enum(r.a),
            PropKind::Flags => PropValue::Flags(r.a),
            PropKind::Struct => PropValue::Struct(self.sec.group(r.at, r.a, r.b)?),
            PropKind::Block => PropValue::Block(node_ref(r.a, u32::MAX)),
            PropKind::Curve => PropValue::Curve(PropCurve {
                sec: self.sec,
                first: r.a,
                count: r.b,
                pre: wrap(r.c as u8)?,
                post: wrap((r.c >> 8) as u8)?,
            }),
        })
    }

    /// The fields in authored order, as (key, value): what an inspector or a
    /// debug print shows.
    pub fn fields(&self) -> impl Iterator<Item = (&'a str, PropValue<'a>)> + '_ {
        (0..self.len()).filter_map(|i| {
            let r = self.raw(i)?;
            Some((r.key, self.value(r)?))
        })
    }

    /// The value of `key`, whatever its type.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn get(&self, key: &str) -> Option<PropValue<'a>> {
        let r = self.find(key)?;
        self.value(r)
    }

    pub fn get_i32(&self, key: &str) -> Option<i32> {
        let r = self.find(key)?;
        (r.tag == PropKind::I32 as u8).then_some(r.a as i32)
    }

    pub fn get_f32(&self, key: &str) -> Option<f32> {
        let r = self.find(key)?;
        (r.tag == PropKind::F32 as u8).then(|| f32::from_bits(r.a))
    }

    pub fn get_bool(&self, key: &str) -> Option<bool> {
        let r = self.find(key)?;
        (r.tag == PropKind::Bool as u8).then_some(r.a != 0)
    }

    pub fn get_str(&self, key: &str) -> Option<&'a str> {
        let r = self.find(key)?;
        (r.tag == PropKind::Str as u8)
            .then(|| self.sec.pool_str(r.a, r.b))
            .flatten()
    }

    pub fn get_vec2(&self, key: &str) -> Option<Vec2> {
        let r = self.find(key)?;
        (r.tag == PropKind::Vec2 as u8).then(|| Vec2::new(f32::from_bits(r.a), f32::from_bits(r.b)))
    }

    pub fn get_vec3(&self, key: &str) -> Option<Vec3> {
        let r = self.find(key)?;
        (r.tag == PropKind::Vec3 as u8).then(|| {
            Vec3::new(
                f32::from_bits(r.a),
                f32::from_bits(r.b),
                f32::from_bits(r.c),
            )
        })
    }

    pub fn get_color(&self, key: &str) -> Option<Color> {
        let r = self.find(key)?;
        (r.tag == PropKind::Color as u8).then(|| {
            let [cr, cg, cb, ca] = r.a.to_le_bytes();
            Color::rgba(cr, cg, cb, ca)
        })
    }

    /// An asset handle: wrap it as the asset's id type (`ModelId(id)`,
    /// `SpriteId(id)`, `SoundId(id)`).
    pub fn get_asset(&self, key: &str) -> Option<u32> {
        let r = self.find(key)?;
        (r.tag == PropKind::Asset as u8).then_some(r.a)
    }

    /// The index of the scene node an entity field points at (the index
    /// `BakedScene::node` and the exported `NODES` use). `None` when the
    /// field is missing, not an entity, or left unset.
    pub fn get_ref(&self, key: &str) -> Option<usize> {
        let r = self.find(key)?;
        (r.tag == PropKind::Entity as u8)
            .then(|| node_ref(r.a, self.sec.nodes))
            .flatten()
    }

    /// The index, in the project's schema, of the value an enumeration has.
    pub fn get_enum(&self, key: &str) -> Option<u32> {
        let r = self.find(key)?;
        (r.tag == PropKind::Enum as u8).then_some(r.a)
    }

    /// The flags that are on: bit `i` is the schema's option `i`.
    pub fn get_flags(&self, key: &str) -> Option<u32> {
        let r = self.find(key)?;
        (r.tag == PropKind::Flags as u8).then_some(r.a)
    }

    /// A structure: its fields are read as a block's are.
    pub fn get_struct(&self, key: &str) -> Option<PropFields<'a>> {
        let r = self.find(key)?;
        (r.tag == PropKind::Struct as u8)
            .then(|| self.sec.group(r.at, r.a, r.b))
            .flatten()
    }

    /// The block a reference points at (its node is [`Props::node`]). `None`
    /// when the field is missing, not a reference to a block, or left unset.
    pub fn get_block(&self, key: &str) -> Option<Props<'a>> {
        let r = self.find(key)?;
        (r.tag == PropKind::Block as u8)
            .then(|| self.sec.entry(r.a as usize))
            .flatten()
    }

    /// A curve, to [`evaluate`](PropCurve::evaluate).
    pub fn get_curve(&self, key: &str) -> Option<PropCurve<'a>> {
        match self.get(key)? {
            PropValue::Curve(c) => Some(c),
            _ => None,
        }
    }

    /// A list field. Read its elements by their type (`f32(i)`, `entity(i)`).
    pub fn get_list(&self, key: &str) -> Option<PropList<'a>> {
        match self.get(key)? {
            PropValue::List(l) => Some(l),
            _ => None,
        }
    }
}

fn node_ref(v: u32, nodes: u32) -> Option<usize> {
    (v != NO_NODE && v < nodes).then_some(v as usize)
}

/// A field's value, whatever its type.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PropValue<'a> {
    I32(i32),
    F32(f32),
    Bool(bool),
    Str(&'a str),
    Vec2(Vec2),
    Vec3(Vec3),
    Color(Color),
    Asset(u32),
    /// The node's index, `None` when unset.
    Entity(Option<usize>),
    Enum(u32),
    Flags(u32),
    Struct(PropFields<'a>),
    /// The block's, for [`PropsSection::entry`]; `None` when unset.
    Block(Option<usize>),
    Curve(PropCurve<'a>),
    List(PropList<'a>),
}

/// A list field: elements of one [`PropKind`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PropList<'a> {
    sec: PropsSection<'a>,
    kind: PropKind,
    /// The list's own field: a structure in it lies after.
    at: u32,
    first: u32,
    count: u32,
}

impl<'a> PropList<'a> {
    /// The type of every element.
    pub fn kind(&self) -> PropKind {
        self.kind
    }

    /// How many elements (never more than the section holds).
    pub fn len(&self) -> usize {
        let held = self.sec.counts().map_or(0, |c| {
            c.words.saturating_sub(self.first as usize) / self.kind.words()
        });
        (self.count as usize).min(held)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Word `k` of element `i`; `None` past the list or the section.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn word(&self, i: usize, k: usize) -> Option<u32> {
        if i >= self.len() {
            return None;
        }
        let at = (self.first as usize).checked_add(i.checked_mul(self.kind.words())?)?;
        self.sec.word(at.checked_add(k)?)
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn typed(&self, kind: PropKind, i: usize, k: usize) -> Option<u32> {
        if self.kind != kind {
            return None;
        }
        self.word(i, k)
    }

    pub fn i32(&self, i: usize) -> Option<i32> {
        self.typed(PropKind::I32, i, 0).map(|v| v as i32)
    }

    pub fn f32(&self, i: usize) -> Option<f32> {
        self.typed(PropKind::F32, i, 0).map(f32::from_bits)
    }

    pub fn bool(&self, i: usize) -> Option<bool> {
        self.typed(PropKind::Bool, i, 0).map(|v| v != 0)
    }

    pub fn str(&self, i: usize) -> Option<&'a str> {
        let (off, len) = (
            self.typed(PropKind::Str, i, 0)?,
            self.typed(PropKind::Str, i, 1)?,
        );
        self.sec.pool_str(off, len)
    }

    pub fn vec2(&self, i: usize) -> Option<Vec2> {
        Some(Vec2::new(
            f32::from_bits(self.typed(PropKind::Vec2, i, 0)?),
            f32::from_bits(self.typed(PropKind::Vec2, i, 1)?),
        ))
    }

    pub fn vec3(&self, i: usize) -> Option<Vec3> {
        Some(Vec3::new(
            f32::from_bits(self.typed(PropKind::Vec3, i, 0)?),
            f32::from_bits(self.typed(PropKind::Vec3, i, 1)?),
            f32::from_bits(self.typed(PropKind::Vec3, i, 2)?),
        ))
    }

    pub fn color(&self, i: usize) -> Option<Color> {
        let [r, g, b, a] = self.typed(PropKind::Color, i, 0)?.to_le_bytes();
        Some(Color::rgba(r, g, b, a))
    }

    pub fn asset(&self, i: usize) -> Option<u32> {
        self.typed(PropKind::Asset, i, 0)
    }

    /// The node's index; `None` past the list, for another type or unset.
    pub fn entity(&self, i: usize) -> Option<usize> {
        self.typed(PropKind::Entity, i, 0)
            .and_then(|v| node_ref(v, self.sec.nodes))
    }

    /// The index of an enumeration's value in the schema.
    pub fn enum_index(&self, i: usize) -> Option<u32> {
        self.typed(PropKind::Enum, i, 0)
    }

    pub fn flags(&self, i: usize) -> Option<u32> {
        self.typed(PropKind::Flags, i, 0)
    }

    /// Element `i` of a list of structures.
    pub fn fields(&self, i: usize) -> Option<PropFields<'a>> {
        let (first, count) = (
            self.typed(PropKind::Struct, i, 0)?,
            self.typed(PropKind::Struct, i, 1)?,
        );
        self.sec.group(self.at, first, count)
    }

    /// The block element `i` points at; `None` when unset.
    pub fn block(&self, i: usize) -> Option<Props<'a>> {
        self.sec.entry(self.typed(PropKind::Block, i, 0)? as usize)
    }
}

/// A keyframe curve of a field: [`Curve`](crate::Curve) over the section's
/// bytes, nothing copied.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PropCurve<'a> {
    sec: PropsSection<'a>,
    first: u32,
    count: u32,
    pre: Wrap,
    post: Wrap,
}

impl PropCurve<'_> {
    /// How many keys (never more than the section holds).
    pub fn len(&self) -> usize {
        let held = self.sec.counts().map_or(0, |c| {
            c.words.saturating_sub(self.first as usize) / CURVE_KEY_WORDS
        });
        (self.count as usize).min(held)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn pre(&self) -> Wrap {
        self.pre
    }

    pub fn post(&self) -> Wrap {
        self.post
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn key(&self, i: usize) -> Option<CurveKey> {
        if i >= self.len() {
            return None;
        }
        let at = (self.first as usize).checked_add(i.checked_mul(CURVE_KEY_WORDS)?)?;
        let f = |k: usize| Some(f32::from_bits(self.sec.word(at.checked_add(k)?)?));
        Some(CurveKey::new(f(0)?, f(1)?, f(2)?, f(3)?))
    }

    /// The value at `t`, the bits [`Curve::evaluate`](crate::Curve::evaluate)
    /// gives for the same keys.
    pub fn evaluate(&self, t: f32) -> f32 {
        let zero = CurveKey::new(0.0, 0.0, 0.0, 0.0);
        let key = |i: usize| self.key(i).unwrap_or(zero);
        eval_with(self.len(), key, self.pre, self.post, t)
    }
}
