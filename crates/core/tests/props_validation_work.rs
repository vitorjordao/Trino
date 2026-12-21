//! The props validator's work is linear in the section's length (issue
//! #174, ADR 0053 §7): sections crafted to make a validator quadratic (many
//! fields sharing one long text, many lists over the same words, a node
//! full of keys with long common prefixes) are counted in steps
//! (`PropsSection::validation_steps`), not timed.

mod common;

use common::*;
use trino_core::props::{PROPS_ENTRY_BYTES, PROPS_FIELD_BYTES, PROPS_HEADER, PROPS_MAX_FIELDS};
use trino_core::{PropKind, PropsError, PropsSection};

/// The bound the validator documents: the length plus 2 559 steps per field.
fn bound(bytes: &[u8]) -> u64 {
    let fields = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as u64;
    bytes.len() as u64 + 2559 * fields
}

/// `n` entries of one text field each, every field pointing at the same
/// `len`-byte text (the writer interns strings, so this is a real shape).
fn shared_text(n: u32, len: usize) -> Vec<u8> {
    let mut b = Vec::new();
    for v in [n, n, 0, (len + 2) as u32] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    // Pool: "k" (kind and key), "t", then the text.
    for i in 0..n {
        for v in [i, 0, 1, i, 1] {
            b.extend_from_slice(&v.to_le_bytes());
        }
    }
    for _ in 0..n {
        for v in [1u32, 1 | (3 << 16), 2, len as u32, 0] {
            b.extend_from_slice(&v.to_le_bytes());
        }
    }
    b.extend_from_slice(b"kt");
    b.extend(std::iter::repeat_n(b'a', len));
    b
}

#[test]
fn many_fields_sharing_one_long_text_validate_in_linear_work() {
    let bytes = shared_text(2000, 64 * 1024);
    let (r, steps) = PropsSection::validation_steps(&bytes, usize::MAX);
    assert_eq!(r, Ok(()));
    // A validator that read the text once per field: 2000 x 64 KiB.
    assert!(
        steps <= bound(&bytes),
        "{steps} steps for {} bytes",
        bytes.len()
    );
    assert!(
        steps < 2 * bytes.len() as u64,
        "{steps} steps for {} bytes",
        bytes.len()
    );
}

#[test]
fn many_lists_over_the_same_words_are_refused_at_once() {
    // One node, 256 list fields, every one claiming all 4096 words.
    let (fields, words) = (PROPS_MAX_FIELDS as u32, 4096u32);
    let mut b = Vec::new();
    let keys: Vec<String> = (0..fields).map(|i| format!("{i:03}")).collect();
    let pool: String = std::iter::once("x")
        .chain(keys.iter().map(String::as_str))
        .collect();
    for v in [1, fields, words, pool.len() as u32] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for v in [0u32, 0, 1, 0, fields] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for i in 0..fields {
        let tag = u32::from(trino_core::props::PROP_LIST | PropKind::I32 as u8);
        for v in [1 + 3 * i, 3 | (tag << 16), 0, words, 0] {
            b.extend_from_slice(&v.to_le_bytes());
        }
    }
    b.extend(std::iter::repeat_n(0u8, words as usize * 4));
    b.extend_from_slice(pool.as_bytes());
    assert_eq!(
        b.len(),
        PROPS_HEADER + PROPS_ENTRY_BYTES + 256 * PROPS_FIELD_BYTES + 4 * 4096 + pool.len()
    );
    let (r, steps) = PropsSection::validation_steps(&b, usize::MAX);
    assert_eq!(r, Err(PropsError::BadField));
    // The first list is read (4096 words), the second is refused.
    assert!(steps < 2 * 4096 + 4096, "{steps}");
}

#[test]
fn the_duplicate_key_search_stays_within_its_bound() {
    // Nodes full of distinct 255-byte keys that differ in the last byte
    // only (the most a compare can cost), all nodes sharing the same keys.
    let n = PROPS_MAX_FIELDS;
    let keys: Vec<String> = (0..n)
        .map(|i| {
            format!(
                "{}{}",
                "p".repeat(253),
                char::from_u32(0x100 + i as u32).unwrap()
            )
        })
        .collect();
    let fields: Vec<(&str, PropV)> = keys.iter().map(|k| (k.as_str(), PropV::I32(1))).collect();
    let entries: Vec<PropEntry> = (0..8)
        .map(|node| {
            (
                node,
                "x",
                fields.iter().map(|(k, _)| (*k, PropV::I32(1))).collect(),
            )
        })
        .collect();
    let bytes = props_section(&entries);
    let (r, steps) = PropsSection::validation_steps(&bytes, usize::MAX);
    assert_eq!(r, Ok(()));
    assert!(steps <= bound(&bytes), "{steps} > {}", bound(&bytes));
    // One more field than the limit is refused before any search.
    let mut over = fields;
    over.push(("extra", PropV::I32(0)));
    let bytes = props_section(&[(0, "x", over)]);
    assert_eq!(
        PropsSection::parse(&bytes).unwrap_err(),
        PropsError::BadEntry
    );
}

#[test]
fn every_section_the_tests_build_stays_within_the_bound() {
    let samples = [
        props_section(&[]),
        props_section(&[(
            0,
            "x",
            vec![
                ("a", PropV::Str("text")),
                (
                    "b",
                    PropV::List(PropKind::Str, vec![PropV::Str("u"), PropV::Str("v")]),
                ),
            ],
        )]),
        shared_text(10, 10),
    ];
    for b in &samples {
        let (r, steps) = PropsSection::validation_steps(b, usize::MAX);
        assert_eq!(r, Ok(()));
        assert!(steps <= bound(b), "{steps} > {}", bound(b));
    }
}
