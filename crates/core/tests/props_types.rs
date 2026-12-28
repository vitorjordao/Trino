//! Enumerations, flags, structures, references to a block and curves in a
//! props section (issue #326, ADR 0098): the reader and the validator over
//! hand-built bytes.

use trino_core::curve::{Curve, CurveKey, Wrap};
use trino_core::props::{PROPS_MAX_DEPTH, PROPS_MAX_FIELDS};
use trino_core::{NO_NODE, PropKind, PropValue, PropsError, PropsSection};

const LIST: u8 = 0x80;

/// (key, is the last of its structure, tag, a, b, c)
type Field = (&'static str, bool, u8, u32, u32, u32);

/// Blocks as (node, fields, of them its own), the fields' records, the words.
#[derive(Clone)]
struct Raw {
    blocks: Vec<(u32, u32, u32)>,
    fields: Vec<Field>,
    words: Vec<u32>,
}

impl Raw {
    fn bytes(&self) -> Vec<u8> {
        let mut pool = String::from("kind");
        let mut out: Vec<u32> = Vec::new();
        for (node, first, own) in &self.blocks {
            out.extend([*node, 0, 4, *first, *own]);
        }
        for (key, last, tag, a, b, c) in &self.fields {
            let at = pool.len() as u32;
            pool.push_str(key);
            let packed = key.len() as u32 | u32::from(*tag) << 16 | u32::from(*last) << 24;
            out.extend([at, packed, *a, *b, *c]);
        }
        out.extend(&self.words);
        let counts = [
            self.blocks.len(),
            self.fields.len(),
            self.words.len(),
            pool.len(),
        ];
        let all = counts.iter().map(|n| *n as u32).chain(out);
        let mut bytes: Vec<u8> = all.flat_map(u32::to_le_bytes).collect();
        bytes.extend(pool.as_bytes());
        bytes
    }

    fn refused(&self, why: PropsError, what: &str) {
        let bytes = self.bytes();
        assert_eq!(PropsSection::parse(&bytes), Err(why), "{what}");
        // Not validated, it is still walked to its end.
        walk(&PropsSection::new(&bytes));
    }
}

fn walk(sec: &PropsSection) -> usize {
    fn fields(f: &trino_core::PropFields, depth: usize) -> usize {
        assert!(depth < 100, "it goes round");
        let one = |(key, v)| match v {
            PropValue::Struct(inner) => 1 + fields(&inner, depth + 1),
            PropValue::Curve(c) => 1 + c.evaluate(0.5).is_nan() as usize,
            PropValue::List(l) => {
                let each = (0..l.len()).filter_map(|i| l.fields(i));
                1 + each.map(|g| fields(&g, depth + 1)).sum::<usize>()
            }
            _ => 1 + usize::from(f.get_block(key).is_some_and(|b| b.kind().is_empty())),
        };
        f.fields().map(one).sum()
    }
    sec.iter().map(|p| fields(&p, 0)).sum()
}

const KEYS: [CurveKey; 3] = [
    CurveKey::new(-1.0, 0.0, 0.0, 2.0),
    CurveKey::new(0.5, 3.0, -1.0, f32::INFINITY),
    CurveKey::new(2.0, 1.0, 0.25, 0.0),
];

/// One of each. The second block's structures: `s` {x, in {y}}, and the list
/// `l` of two, the second empty.
fn sample() -> Raw {
    let k = |k: PropKind| k as u8;
    Raw {
        blocks: vec![(3, 0, 1), (3, 1, 7)],
        fields: vec![
            ("n", false, k(PropKind::I32), 7, 0, 0),
            ("mode", false, k(PropKind::Enum), 2, 0, 0),
            ("on", false, k(PropKind::Flags), 0x8000_0005, 0, 0),
            ("s", false, k(PropKind::Struct), 8, 2, 0),
            ("to", false, k(PropKind::Block), 0, 0, 0),
            ("fade", false, k(PropKind::Curve), 0, 3, 0x0201),
            ("l", false, LIST | k(PropKind::Struct), 12, 2, 0),
            ("tos", false, LIST | k(PropKind::Block), 16, 2, 0),
            ("x", false, k(PropKind::I32), 8, 0, 0),
            ("in", true, k(PropKind::Struct), 11, 1, 0),
            ("z", true, k(PropKind::I32), 10, 0, 0),
            ("y", true, k(PropKind::I32), 9, 0, 0),
        ],
        words: KEYS
            .iter()
            .flat_map(|k| [k.time, k.value, k.in_tangent, k.out_tangent])
            .map(f32::to_bits)
            .chain([10, 1, 11, 0, 1, NO_NODE])
            .collect(),
    }
}

#[test]
fn each_new_type_reads_back() {
    let bytes = sample().bytes();
    let sec = PropsSection::parse_for(&bytes, 4).unwrap();
    let p = sec.blocks(3).nth(1).unwrap();
    assert_eq!(p.get_enum("mode"), Some(2));
    assert_eq!(p.get_flags("on"), Some(0x8000_0005));
    let s = p.get_struct("s").unwrap();
    assert_eq!(s.get_i32("x"), Some(8));
    assert_eq!(s.get_struct("in").unwrap().get_i32("y"), Some(9));
    assert_eq!(s.len(), 2);
    let to = p.get_block("to").unwrap();
    assert_eq!((to.node(), to.get_i32("n")), (3, Some(7)));
    let l = p.get_list("l").unwrap();
    assert_eq!((l.kind(), l.len()), (PropKind::Struct, 2));
    assert_eq!(l.fields(0).unwrap().get_i32("z"), Some(10));
    assert!(l.fields(1).unwrap().is_empty() && l.fields(2).is_none());
    let tos = p.get_list("tos").unwrap();
    assert!(tos.block(0).unwrap().get_enum("mode").is_some() && tos.block(1).is_none());
    assert_eq!(walk(&sec), 12);
    // Another type's getter says nothing.
    for key in ["mode", "on", "to", "s", "fade", "l"] {
        assert_eq!(p.get_i32(key), None);
        assert_eq!(p.get_ref(key), None);
    }
    assert!(p.get_enum("on").is_none() && p.get_flags("mode").is_none());
    assert!(p.get_struct("to").is_none() && p.get_block("mode").is_none());
    assert!(p.get_curve("s").is_none() && p.get_curve("none").is_none());
}

/// The curve read from the bytes has the bits of the core's over its keys.
#[test]
fn a_curve_evaluates_as_the_cores() {
    let bytes = sample().bytes();
    let sec = PropsSection::parse(&bytes).unwrap();
    let read = sec.entry(1).unwrap().get_curve("fade").unwrap();
    assert_eq!((read.pre(), read.post()), (Wrap::Loop, Wrap::PingPong));
    assert_eq!(read.len(), 3);
    assert_eq!([0, 1, 2].map(|i| read.key(i).unwrap()), KEYS);
    assert_eq!(read.key(3), None);
    let own = Curve::new(&KEYS, Wrap::Loop, Wrap::PingPong);
    for i in -400..=400 {
        let t = i as f32 * 0.037;
        assert_eq!(read.evaluate(t).to_bits(), own.evaluate(t).to_bits(), "{t}");
    }
    assert_eq!(read.evaluate(f32::NAN), 0.0);
}

#[test]
fn what_the_writer_never_writes_is_refused() {
    use PropsError::{BadEntry, BadField, BadRef};
    let good = sample();
    let with = |edit: &dyn Fn(&mut Raw), why, what: &str| {
        let mut raw = good.clone();
        edit(&mut raw);
        raw.refused(why, what);
    };
    with(
        &|r| r.fields[3].3 = 1,
        BadField,
        "a structure that points back",
    );
    with(&|r| r.fields[3].3 = 3, BadField, "a structure at itself");
    with(&|r| r.fields[3].3 = 9, BadField, "a gap");
    with(&|r| r.fields[3].4 = 1, BadField, "a structure cut short");
    with(
        &|r| r.fields[3].4 = 3,
        BadField,
        "one that takes the next one's",
    );
    with(
        &|r| r.fields[3].4 = u32::MAX,
        BadField,
        "one past the table",
    );
    with(&|r| r.fields[9].1 = false, BadField, "no last field");
    with(&|r| r.fields[8].1 = true, BadField, "two last fields");
    with(
        &|r| r.fields[1].1 = true,
        BadField,
        "a block's field that says last",
    );
    with(
        &|r| r.fields[8].0 = "in",
        BadField,
        "a key twice in a structure",
    );
    with(&|r| r.fields[9].3 = 8, BadField, "a structure in itself");
    with(
        &|r| r.words[12] = 8,
        BadField,
        "an element that shares another's",
    );
    with(&|r| r.fields[4].3 = 2, BadRef, "a block past the entries");
    with(&|r| r.words[16] = 9, BadRef, "an element past the entries");
    with(&|r| r.fields[5].4 = 0, BadField, "a curve with no key");
    with(&|r| r.fields[5].5 = 3, BadField, "an unknown wrap");
    with(
        &|r| r.fields[5].5 = 1 << 16,
        BadField,
        "a curve's unused bits",
    );
    with(
        &|r| r.words[4] = (-1.0f32).to_bits(),
        BadField,
        "a time twice",
    );
    with(
        &|r| r.words[1] = f32::NAN.to_bits(),
        BadField,
        "a value that is not one",
    );
    with(
        &|r| r.words[3] = f32::NAN.to_bits(),
        BadField,
        "a slope that is not one",
    );
    with(
        &|r| r.fields[5].3 = 1,
        BadField,
        "a curve's words elsewhere",
    );
    with(&|r| r.fields[7].2 = LIST | 13, BadField, "a list of curves");
    with(&|r| r.fields[1].2 = 14, BadField, "a tag of a later engine");
    with(
        &|r| r.fields[1].4 = 1,
        BadField,
        "an enumeration's unused word",
    );
    with(
        &|r| r.fields.push(("w", true, 0, 0, 0, 0)),
        BadEntry,
        "a field of nobody",
    );
    // The same key in two structures, and in what holds them, is fine.
    let mut same = good.clone();
    same.fields[8].0 = "s";
    same.fields[11].0 = "s";
    assert!(PropsSection::parse(&same.bytes()).is_ok());
}

/// The work stays linear: a list that names the same big structure over and
/// over is refused at its second element.
#[test]
fn validation_stays_linear() {
    let k = PropKind::Struct as u8;
    let bound = |raw: &Raw| {
        let bytes = raw.bytes();
        let (r, steps) = PropsSection::validation_steps(&bytes, usize::MAX);
        let most = bytes.len() as u64 + 2559 * raw.fields.len() as u64;
        assert!(steps <= most, "{steps} > {most}");
        r
    };
    let n = PROPS_MAX_FIELDS as u32;
    let mut shared = Raw {
        blocks: vec![(0, 0, 1)],
        fields: vec![("l", false, LIST | k, 0, 5000, 0)],
        words: (0..5000).flat_map(|_| [1, n]).collect(),
    };
    let names: Vec<String> = (0..n).map(|i| format!("{i:03}")).collect();
    for (i, name) in names.iter().enumerate() {
        let name: &'static str = Box::leak(name.clone().into_boxed_str());
        shared.fields.push((name, i as u32 + 1 == n, 0, 1, 0, 0));
    }
    assert_eq!(bound(&shared), Err(PropsError::BadField));
    // Four hundred blocks of a list of structures: each record is read once.
    let own = 400u32;
    let mut wide = Raw {
        blocks: Vec::new(),
        fields: Vec::new(),
        words: Vec::new(),
    };
    for b in 0..own {
        let at = wide.fields.len() as u32;
        wide.blocks.push((b, at, 1));
        let words = wide.words.len() as u32;
        wide.fields.push(("l", false, LIST | k, words, 30, 0));
        for i in 0..30 {
            wide.words.extend([at + 1 + i, 1]);
            wide.fields.push(("x", true, 0, i, 0, 0));
        }
    }
    assert_eq!(bound(&wide), Ok(()));
}

/// Structures in structures end at a fixed depth, so a game that walks what
/// was validated needs no guard of its own.
#[test]
fn a_chain_of_structures_has_an_end() {
    let k = PropKind::Struct as u8;
    let chain = |deep: u32| Raw {
        blocks: vec![(0, 0, 1)],
        fields: (0..=deep)
            .map(|i| match i {
                i if i == deep => ("s", i > 0, 0, 0, 0, 0),
                i => ("s", i > 0, k, i + 1, 1, 0),
            })
            .collect(),
        words: Vec::new(),
    };
    for deep in 0..=PROPS_MAX_DEPTH as u32 {
        assert_eq!(PropsSection::parse(&chain(deep).bytes()).err(), None);
    }
    chain(PROPS_MAX_DEPTH as u32 + 1).refused(PropsError::BadField, "one deeper");
    // As many as a file holds are refused at once, not after them all.
    let bytes = chain(3000).bytes();
    let (r, steps) = PropsSection::validation_steps(&bytes, usize::MAX);
    assert_eq!(r, Err(PropsError::BadField));
    assert!(steps < 100 + 4 * 3001, "{steps}");
}
