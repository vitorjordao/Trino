//! The export's binary container (§3.2): a mesh's or a sampled clip's
//! streams, little-endian, every offset and the length a multiple of 8.
//!
//! [`parse`] is strict: a file it accepts has exactly the layout the
//! format writes (table order, alignment, zero padding, the header's
//! length), so a reader can index the streams without another check.

use std::fmt;

/// `"TUXB"`.
pub const MAGIC: [u8; 4] = *b"TUXB";
/// The container version this reader knows.
pub const VERSION: u16 = 1;
/// A mesh's streams (§7.1).
pub const KIND_MESH: u16 = 1;
/// A clip's samples (§8.2).
pub const KIND_CLIP: u16 = 2;

const HEADER: usize = 32;
const ENTRY: usize = 32;

/// A stream's element type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Elem {
    U8,
    U16,
    U32,
    I32,
    F32,
}

impl Elem {
    fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            1 => Elem::U8,
            2 => Elem::U16,
            3 => Elem::U32,
            4 => Elem::I32,
            5 => Elem::F32,
            _ => return None,
        })
    }

    /// The type's number in a stream entry.
    pub fn code(self) -> u8 {
        match self {
            Elem::U8 => 1,
            Elem::U16 => 2,
            Elem::U32 => 3,
            Elem::I32 => 4,
            Elem::F32 => 5,
        }
    }

    /// Bytes per component.
    pub fn size(self) -> usize {
        match self {
            Elem::U8 => 1,
            Elem::U16 => 2,
            Elem::U32 | Elem::I32 | Elem::F32 => 4,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Elem::U8 => "u8",
            Elem::U16 => "u16",
            Elem::U32 => "u32",
            Elem::I32 => "i32",
            Elem::F32 => "f32",
        }
    }
}

/// One stream of a container.
#[derive(Clone, Debug)]
pub struct Stream<'a> {
    /// Four ASCII bytes, padded with spaces (`"POS "`).
    pub tag: [u8; 4],
    pub elem: Elem,
    /// Components per element, 1 to 16.
    pub components: usize,
    /// The blend-shape frame; 0 elsewhere.
    pub index: u16,
    /// Elements.
    pub count: usize,
    /// `count × components × elem.size()` bytes.
    pub data: &'a [u8],
}

impl Stream<'_> {
    /// The tag as text.
    pub fn tag_str(&self) -> &str {
        std::str::from_utf8(&self.tag).unwrap_or("????")
    }

    /// Components in the whole stream.
    pub fn len(&self) -> usize {
        self.count * self.components
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Component `i` of an `f32` stream.
    pub fn f32(&self, i: usize) -> f32 {
        debug_assert_eq!(self.elem, Elem::F32);
        let b = &self.data[i * 4..i * 4 + 4];
        f32::from_le_bytes([b[0], b[1], b[2], b[3]])
    }

    /// Component `i` of a `u32` stream.
    pub fn u32(&self, i: usize) -> u32 {
        debug_assert_eq!(self.elem, Elem::U32);
        let b = &self.data[i * 4..i * 4 + 4];
        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
    }

    /// Component `i` of a `u16` stream.
    pub fn u16(&self, i: usize) -> u16 {
        debug_assert_eq!(self.elem, Elem::U16);
        let b = &self.data[i * 2..i * 2 + 2];
        u16::from_le_bytes([b[0], b[1]])
    }

    /// Every component of an `f32` stream.
    pub fn f32s(&self) -> impl Iterator<Item = f32> + '_ {
        debug_assert_eq!(self.elem, Elem::F32);
        self.data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
    }

    /// Every component of a `u32` stream.
    pub fn u32s(&self) -> impl Iterator<Item = u32> + '_ {
        debug_assert_eq!(self.elem, Elem::U32);
        self.data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| u32::from_le_bytes(*b))
    }

    /// Every component of a `u16` stream.
    pub fn u16s(&self) -> impl Iterator<Item = u16> + '_ {
        debug_assert_eq!(self.elem, Elem::U16);
        self.data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
    }
}

/// A parsed container, borrowing the file's bytes.
#[derive(Clone, Debug)]
pub struct Tuxb<'a> {
    /// [`KIND_MESH`], [`KIND_CLIP`] or a later kind.
    pub kind: u16,
    /// In table order.
    pub streams: Vec<Stream<'a>>,
}

impl<'a> Tuxb<'a> {
    /// The stream with this tag (and index 0).
    pub fn stream(&self, tag: &[u8; 4]) -> Option<&Stream<'a>> {
        self.stream_at(tag, 0)
    }

    /// The stream with this tag and index (a blend-shape frame).
    pub fn stream_at(&self, tag: &[u8; 4], index: u16) -> Option<&Stream<'a>> {
        self.streams
            .iter()
            .find(|s| &s.tag == tag && s.index == index)
    }
}

/// Why bytes are not a container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TuxbError(pub String);

impl fmt::Display for TuxbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn err<T>(message: impl Into<String>) -> Result<T, TuxbError> {
    Err(TuxbError(message.into()))
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    let mut v = [0u8; 8];
    v.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(v)
}

fn align8(v: u64) -> u64 {
    v.div_ceil(8) * 8
}

/// Parses a container, checking everything §3.2 says about its layout.
pub fn parse(bytes: &[u8]) -> Result<Tuxb<'_>, TuxbError> {
    if bytes.len() < HEADER {
        return err(format!(
            "{} bytes: shorter than the 32-byte header",
            bytes.len()
        ));
    }
    if bytes[..4] != MAGIC {
        return err("the magic is not \"TUXB\"");
    }
    let version = u16_at(bytes, 4);
    if version != VERSION {
        return err(format!(
            "container version {version}: this reader knows {VERSION}"
        ));
    }
    let kind = u16_at(bytes, 6);
    let count = u32_at(bytes, 8) as u64;
    let first = u32_at(bytes, 12) as u64;
    let length = u64_at(bytes, 16);
    if u64_at(bytes, 24) != 0 {
        return err("the header's reserved bytes are not zero");
    }
    if length != bytes.len() as u64 {
        return err(format!(
            "the header says {length} bytes, the file has {}",
            bytes.len()
        ));
    }
    if !length.is_multiple_of(8) {
        return err(format!("the length {length} is not a multiple of 8"));
    }
    // The table must fit before anything is allocated from its count.
    let table_end = HEADER as u64 + ENTRY as u64 * count;
    if table_end > length {
        return err(format!(
            "{count} streams: the table passes the end of the file"
        ));
    }
    if first != table_end {
        return err(format!(
            "the first stream's offset is {first}, not {table_end} (32 + 32 x {count})"
        ));
    }

    let mut streams = Vec::with_capacity(count as usize);
    let mut next = table_end;
    for i in 0..count as usize {
        let e = &bytes[HEADER + ENTRY * i..HEADER + ENTRY * (i + 1)];
        let tag = [e[0], e[1], e[2], e[3]];
        let name = String::from_utf8_lossy(&tag).into_owned();
        if !tag.iter().all(|b| (0x20..0x7f).contains(b)) {
            return err(format!("stream {i}: the tag is not ASCII"));
        }
        let Some(elem) = Elem::from_code(e[4]) else {
            return err(format!("stream {name:?}: element type {} is unknown", e[4]));
        };
        let components = e[5] as usize;
        if !(1..=16).contains(&components) {
            return err(format!(
                "stream {name:?}: {components} components (1 to 16)"
            ));
        }
        let index = u16_at(e, 6);
        let elements = u32_at(e, 8) as u64;
        if u32_at(e, 12) != 0 {
            return err(format!("stream {name:?}: the reserved bytes are not zero"));
        }
        let offset = u64_at(e, 16);
        let data_len = u64_at(e, 24);
        if elements == 0 {
            return err(format!(
                "stream {name:?}: a stream with no elements is not written"
            ));
        }
        let expected = elements * components as u64 * elem.size() as u64;
        if data_len != expected {
            return err(format!(
                "stream {name:?}: {data_len} bytes for {elements} x {components} {} ({expected})",
                elem.name()
            ));
        }
        if !offset.is_multiple_of(8) {
            return err(format!(
                "stream {name:?}: offset {offset} is not a multiple of 8"
            ));
        }
        if offset != next {
            return err(format!(
                "stream {name:?}: offset {offset}, but the stream before it ends at {next}"
            ));
        }
        let Some(end) = offset.checked_add(data_len).filter(|end| *end <= length) else {
            return err(format!(
                "stream {name:?}: its data passes the end of the file"
            ));
        };
        let padded = align8(end);
        if padded > length {
            return err(format!(
                "stream {name:?}: its padding passes the end of the file"
            ));
        }
        if bytes[end as usize..padded as usize].iter().any(|b| *b != 0) {
            return err(format!("stream {name:?}: the padding after it is not zero"));
        }
        streams.push(Stream {
            tag,
            elem,
            components,
            index,
            count: elements as usize,
            data: &bytes[offset as usize..end as usize],
        });
        next = padded;
    }
    if next != length {
        return err(format!(
            "{} bytes after the last stream",
            length.saturating_sub(next)
        ));
    }
    Ok(Tuxb { kind, streams })
}

/// A stream to write: tag, element type, components per element, index,
/// and the data (`count × components × elem.size()` bytes, little-endian).
pub type StreamSource<'a> = (&'a [u8; 4], Elem, usize, u16, &'a [u8]);

/// Writes a container the way the exporter does: the streams in the order
/// given, each at the next multiple of 8, zero padding. Streams without
/// data are left out (§3.2). For tools and tests; [`parse`] reads it back.
pub fn encode(kind: u16, streams: &[StreamSource]) -> Vec<u8> {
    let streams: Vec<&StreamSource> = streams.iter().filter(|s| !s.4.is_empty()).collect();
    let n = streams.len();
    let first = HEADER + ENTRY * n;
    let mut table = Vec::with_capacity(ENTRY * n);
    let mut data = Vec::new();
    for (tag, elem, components, index, bytes) in streams.iter().copied() {
        let count = bytes.len() / (elem.size() * components.max(&1));
        table.extend_from_slice(*tag);
        table.push(elem.code());
        table.push(*components as u8);
        table.extend_from_slice(&index.to_le_bytes());
        table.extend_from_slice(&(count as u32).to_le_bytes());
        table.extend_from_slice(&0u32.to_le_bytes());
        table.extend_from_slice(&((first + data.len()) as u64).to_le_bytes());
        table.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        data.extend_from_slice(bytes);
        while data.len() % 8 != 0 {
            data.push(0);
        }
    }
    let mut out = Vec::with_capacity(first + data.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&(n as u32).to_le_bytes());
    out.extend_from_slice(&(first as u32).to_le_bytes());
    out.extend_from_slice(&((first + data.len()) as u64).to_le_bytes());
    out.extend_from_slice(&0u64.to_le_bytes());
    out.extend_from_slice(&table);
    out.extend_from_slice(&data);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn floats(v: &[f32]) -> Vec<u8> {
        v.iter().flat_map(|f| f.to_le_bytes()).collect()
    }

    fn sample() -> Vec<u8> {
        let pos = floats(&[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]);
        let idx: Vec<u8> = [0u32, 1, 2].iter().flat_map(|v| v.to_le_bytes()).collect();
        let bix: Vec<u8> = [7u16, 8, 9].iter().flat_map(|v| v.to_le_bytes()).collect();
        encode(
            KIND_MESH,
            &[
                (b"POS ", Elem::F32, 3, 0, &pos),
                (b"IDX ", Elem::U32, 1, 0, &idx),
                (b"BIX ", Elem::U16, 1, 0, &bix),
            ],
        )
    }

    #[test]
    fn a_container_reads_back() {
        let bytes = sample();
        let t = parse(&bytes).unwrap();
        assert_eq!(t.kind, KIND_MESH);
        assert_eq!(t.streams.len(), 3);
        let pos = t.stream(b"POS ").unwrap();
        assert_eq!((pos.count, pos.components, pos.elem), (3, 3, Elem::F32));
        assert_eq!(pos.f32(4), 4.0);
        assert_eq!(pos.f32s().sum::<f32>(), 36.0);
        assert_eq!(
            t.stream(b"IDX ").unwrap().u32s().collect::<Vec<_>>(),
            [0, 1, 2]
        );
        // Six bytes of data, padded to eight.
        let bix = t.stream(b"BIX ").unwrap();
        assert_eq!(bix.data.len(), 6);
        assert_eq!(bix.u16(2), 9);
        assert_eq!(bytes.len() % 8, 0);
        assert!(t.stream(b"NRM ").is_none());
    }

    #[test]
    fn every_truncation_is_refused() {
        let bytes = sample();
        for cut in 0..bytes.len() {
            assert!(parse(&bytes[..cut]).is_err(), "cut at {cut}");
        }
    }

    #[test]
    fn every_damaged_layout_field_is_refused() {
        let good = sample();
        // (offset, new byte, what the message names)
        for (at, byte, what) in [
            (0, b'X', "magic"),
            (4, 2, "version"),
            (8, 4, "first stream"),
            (12, 0, "first stream"),
            (16, 0, "header says"),
            (24, 1, "reserved"),
            (32 + 4, 9, "element type"),
            (32 + 5, 0, "components"),
            (32 + 5, 17, "components"),
            (32 + 8, 4, "bytes for"),
            (32 + 12, 1, "reserved"),
            (32 + 16, 0, "offset"),
            (32 + 24, 0, "bytes for"),
            (good.len() - 1, 1, "padding"),
        ] {
            let mut bad = good.clone();
            bad[at] = byte;
            let e = parse(&bad).unwrap_err();
            assert!(e.0.contains(what), "byte {at}: {e}");
        }
    }

    #[test]
    fn a_count_from_the_header_never_allocates_past_the_file() {
        let mut bad = sample();
        bad[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse(&bad).unwrap_err().0.contains("table"));
    }

    #[test]
    fn an_empty_stream_and_trailing_bytes_are_refused() {
        // The writer leaves an empty stream out; one written by hand is refused.
        let none = encode(KIND_CLIP, &[(b"TRS ", Elem::F32, 10, 0, &[])]);
        assert!(parse(&none).unwrap().streams.is_empty());
        let mut empty = encode(KIND_CLIP, &[(b"TRS ", Elem::F32, 1, 0, &[0; 8])]);
        empty[32 + 8..32 + 12].copy_from_slice(&0u32.to_le_bytes());
        assert!(parse(&empty).unwrap_err().0.contains("no elements"));
        let mut long = sample();
        long.extend_from_slice(&[0; 8]);
        let n = long.len() as u64;
        long[16..24].copy_from_slice(&n.to_le_bytes());
        assert!(
            parse(&long)
                .unwrap_err()
                .0
                .contains("after the last stream")
        );
    }
}
