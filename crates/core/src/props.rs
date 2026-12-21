//! Typed game data on scene nodes (`props`, issue #174, ADR 0051).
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
//! entries  entries x 20: u32 node, kind (u32 pool offset, u32 length),
//!          u32 first field, u32 field count     (ascending by node)
//! fields   fields x 20:  u32 key offset, u16 key length, u8 tag, u8 0,
//!          u32 a, u32 b, u32 c
//! words    u32 x words:  the elements of the lists
//! pool     UTF-8 bytes:  kinds, keys and text values
//! ```
//!
//! Tag `0..=8` is a scalar ([`PropKind`]); `0x80 | kind` is a list of that
//! kind. A scalar keeps its value in `a` (`b`, `c`): `i32`, `f32` bits,
//! bool (0 or 1), text (pool offset, length), `Vec2` (`a`, `b`), `Vec3`
//! (`a`, `b`, `c`), color (`r, g, b, a` bytes), asset id
//! ([`asset_id`](crate::asset_id) of the logical path), entity (the node's
//! index, [`NO_NODE`] when unset). A list keeps (first word, count) in `a`
//! and `b`; each element takes [`PropKind::words`] words in the list area.
//!
//! **The reader never panics and allocates nothing.** Every offset and count
//! comes from the file and is bounds-checked at the read (`get`, checked
//! arithmetic: the consoles' `usize` is 32 bits). [`PropsSection::parse`]
//! validates a whole section once, at load, and [`PropsSection::parse_for`]
//! also holds every node index and reference to the scene's node count. A
//! section that was not validated (the generated code's, wrapped by the
//! `const` [`PropsSection::new`]) reads as `None` where it is damaged.
//!
//! A getter is strict about the type: `get_f32` of an `i32` field is `None`,
//! as is a missing key. When a key is written twice, the first wins (`scene
//! check` refuses duplicates).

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
}

impl PropKind {
    /// Every kind, in tag order.
    pub const ALL: [PropKind; 9] = [
        PropKind::I32,
        PropKind::F32,
        PropKind::Bool,
        PropKind::Str,
        PropKind::Vec2,
        PropKind::Vec3,
        PropKind::Color,
        PropKind::Asset,
        PropKind::Entity,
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
            _ => None,
        }
    }

    /// Words one list element takes in the list area.
    pub const fn words(self) -> usize {
        match self {
            PropKind::Str | PropKind::Vec2 => 2,
            PropKind::Vec3 => 3,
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
    /// Entries out of order, or their fields not laid out one after another.
    BadEntry,
    /// An unknown tag, a bool that is not 0 or 1, a list outside the words.
    BadField,
    /// A node index or a reference past the scene's nodes.
    BadRef,
}

#[inline]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn rd(d: &[u8], at: usize) -> Option<u32> {
    let b = d.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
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
        Self::check(bytes, usize::MAX)
    }

    /// [`parse`](Self::parse), and every node index and entity reference
    /// must name one of the scene's `node_count` nodes.
    pub fn parse_for(bytes: &'a [u8], node_count: usize) -> Result<Self, PropsError> {
        Self::check(bytes, node_count)
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn check(bytes: &'a [u8], node_count: usize) -> Result<Self, PropsError> {
        let counts = Counts::read(bytes).ok_or(PropsError::Truncated)?;
        let (entries, fields, words, pool, end) = counts.layout().ok_or(PropsError::Truncated)?;
        if bytes.len() != end {
            return Err(PropsError::Truncated);
        }
        let sec = PropsSection::new(bytes);
        let text = |off: u32, len: u32| sec.pool_str(off, len).ok_or(PropsError::BadString);
        let node_ok = |n: u32| n == NO_NODE || (n as usize) < node_count;
        let mut next = 0usize;
        let mut prev: Option<u32> = None;
        for i in 0..counts.entries {
            let at = entries + i * PROPS_ENTRY_BYTES;
            let r = |k: usize| rd(bytes, at + k * 4).ok_or(PropsError::Truncated);
            let (node, koff, klen, first, count) = (r(0)?, r(1)?, r(2)?, r(3)?, r(4)?);
            if prev.is_some_and(|p| node <= p) || node == NO_NODE {
                return Err(PropsError::BadEntry);
            }
            if node_count != usize::MAX && (node as usize) >= node_count {
                return Err(PropsError::BadRef);
            }
            prev = Some(node);
            text(koff, klen)?;
            if first as usize != next {
                return Err(PropsError::BadEntry);
            }
            next = next
                .checked_add(count as usize)
                .ok_or(PropsError::BadEntry)?;
        }
        if next != counts.fields {
            return Err(PropsError::BadEntry);
        }
        for j in 0..counts.fields {
            let at = fields + j * PROPS_FIELD_BYTES;
            let r = |k: usize| rd(bytes, at + k * 4).ok_or(PropsError::Truncated);
            let (koff, klen_tag) = (r(0)?, r(1)?);
            let (klen, tag) = (klen_tag & 0xffff, ((klen_tag >> 16) & 0xff) as u8);
            if klen_tag >> 24 != 0 {
                return Err(PropsError::BadField);
            }
            text(koff, klen)?;
            let (a, b, c) = (r(2)?, r(3)?, r(4)?);
            if tag & PROP_LIST != 0 {
                let kind = PropKind::from_code(tag & !PROP_LIST).ok_or(PropsError::BadField)?;
                let need = (b as usize)
                    .checked_mul(kind.words())
                    .and_then(|n| n.checked_add(a as usize))
                    .ok_or(PropsError::BadField)?;
                if need > counts.words || c != 0 {
                    return Err(PropsError::BadField);
                }
                for e in 0..b as usize {
                    let w = |k: usize| {
                        let at = words + (a as usize + e * kind.words() + k) * 4;
                        rd(bytes, at).ok_or(PropsError::Truncated)
                    };
                    match kind {
                        PropKind::Str => {
                            text(w(0)?, w(1)?)?;
                        }
                        PropKind::Bool if w(0)? > 1 => return Err(PropsError::BadField),
                        PropKind::Entity if !node_ok(w(0)?) => return Err(PropsError::BadRef),
                        _ => {}
                    }
                }
                continue;
            }
            match PropKind::from_code(tag).ok_or(PropsError::BadField)? {
                PropKind::Str => {
                    text(a, b)?;
                }
                PropKind::Bool if a > 1 => return Err(PropsError::BadField),
                PropKind::Entity if !node_ok(a) => return Err(PropsError::BadRef),
                _ => {}
            }
        }
        let _ = pool;
        Ok(sec.for_nodes(node_count))
    }

    /// How many nodes have props.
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

    /// The `i`th entry (entries ascend by node).
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn entry(&self, i: usize) -> Option<Props<'a>> {
        let c = self.counts()?;
        if i >= c.entries {
            return None;
        }
        let at = PROPS_HEADER.checked_add(i.checked_mul(PROPS_ENTRY_BYTES)?)?;
        let r = |k: usize| rd(self.bytes, at + k * 4);
        let (node, koff, klen, first, count) = (r(0)?, r(1)?, r(2)?, r(3)?, r(4)?);
        Some(Props {
            sec: *self,
            node,
            kind: self.pool_str(koff, klen)?,
            first,
            count,
        })
    }

    /// Every node with props, by node index.
    pub fn iter(&self) -> impl Iterator<Item = Props<'a>> + '_ {
        (0..self.len()).filter_map(|i| self.entry(i))
    }

    /// The props of node `node` (its index in the scene), `None` when it
    /// has none. A binary search: no allocation.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn props(&self, node: usize) -> Option<Props<'a>> {
        let (mut lo, mut hi) = (0usize, self.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let at = PROPS_HEADER.checked_add(mid.checked_mul(PROPS_ENTRY_BYTES)?)?;
            let n = rd(self.bytes, at)? as usize;
            if n == node {
                return self.entry(mid);
            }
            if n < node {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        None
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn word(&self, i: usize) -> Option<u32> {
        let (_, _, words, ..) = self.counts()?.layout()?;
        rd(self.bytes, words.checked_add(i.checked_mul(4)?)?)
    }
}

/// One node's props: its `kind` and typed fields, read by key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Props<'a> {
    sec: PropsSection<'a>,
    node: u32,
    kind: &'a str,
    first: u32,
    count: u32,
}

/// One field's raw record.
#[derive(Clone, Copy)]
struct Raw<'a> {
    key: &'a str,
    tag: u8,
    a: u32,
    b: u32,
    c: u32,
}

impl<'a> Props<'a> {
    /// The node (its index in the scene) these props belong to.
    pub fn node(&self) -> usize {
        self.node as usize
    }

    /// The authored `kind` (`"patrol"`, `"door"`): what the game switches on.
    pub fn kind(&self) -> &'a str {
        self.kind
    }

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
        Some(Raw {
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
                kind: PropKind::from_code(r.tag & !PROP_LIST)?,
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
    List(PropList<'a>),
}

/// A list field: elements of one [`PropKind`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PropList<'a> {
    sec: PropsSection<'a>,
    kind: PropKind,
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
}
