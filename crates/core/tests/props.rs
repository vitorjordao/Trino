//! Typed game data on scene nodes (issue #174, ADR 0053): the props
//! section's reader over hand-built bytes, inside a v11 TSCN blob, and the
//! guarantees the format makes: a damaged section answers, never panics; a
//! scene without props keeps its version (v9 to v10) and reads as before; `SceneNode` keeps
//! its size.

mod common;

use common::*;
use trino_core::props::{PROPS_ENTRY_BYTES, PROPS_FIELD_BYTES, PROPS_HEADER};
use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
use trino_core::scene::{
    SceneError, TSCN_ENV_V11_BYTES, TSCN_HEADER, TSCN_NODE_BYTES, TSCN_PROPS_VERSION, TSCN_VERSION,
};
use trino_core::{
    BakedScene, Color, NO_NODE, PropKind, PropValue, PropsError, PropsSection, Vec2, Vec3,
};

/// Every type, a list of each kind that matters, and a second entry.
fn sample() -> Vec<u8> {
    props_section(&[
        (
            2,
            "patrol",
            vec![
                ("speed", PropV::F32(1.5)),
                ("laps", PropV::I32(-3)),
                ("loop", PropV::Bool(true)),
                ("label", PropV::Str("north gate")),
                ("home", PropV::Vec2([1.0, 2.0])),
                ("end", PropV::Vec3([3.0, 4.0, 5.0])),
                ("tint", PropV::Color([1, 2, 3, 4])),
                ("model", PropV::Asset(0xdead_beef)),
                ("target", PropV::Entity(5)),
                ("unset", PropV::Entity(NO_NODE)),
                (
                    "stops",
                    PropV::List(
                        PropKind::Vec3,
                        vec![PropV::Vec3([1.0; 3]), PropV::Vec3([2.0; 3])],
                    ),
                ),
                (
                    "names",
                    PropV::List(PropKind::Str, vec![PropV::Str("a"), PropV::Str("bc")]),
                ),
                (
                    "gates",
                    PropV::List(PropKind::Entity, vec![PropV::Entity(0), PropV::Entity(5)]),
                ),
                ("empty", PropV::List(PropKind::F32, vec![])),
            ],
        ),
        (5, "door", vec![("open", PropV::Bool(false))]),
    ])
}

#[test]
fn a_section_reads_back_every_type() {
    let bytes = sample();
    let sec = PropsSection::parse_for(&bytes, 6).unwrap();
    assert_eq!(sec.len(), 2);
    assert!(sec.props(0).is_none() && sec.props(3).is_none() && sec.props(6).is_none());
    let p = sec.props(2).unwrap();
    assert_eq!((p.node(), p.kind(), p.len()), (2, "patrol", 14));
    assert_eq!(p.get_f32("speed"), Some(1.5));
    assert_eq!(p.get_i32("laps"), Some(-3));
    assert_eq!(p.get_bool("loop"), Some(true));
    assert_eq!(p.get_str("label"), Some("north gate"));
    assert_eq!(p.get_vec2("home"), Some(Vec2::new(1.0, 2.0)));
    assert_eq!(p.get_vec3("end"), Some(Vec3::new(3.0, 4.0, 5.0)));
    assert_eq!(p.get_color("tint"), Some(Color::rgba(1, 2, 3, 4)));
    assert_eq!(p.get_asset("model"), Some(0xdead_beef));
    assert_eq!(p.get_ref("target"), Some(5));
    assert_eq!(p.get_ref("unset"), None);
    let stops = p.get_list("stops").unwrap();
    assert_eq!((stops.kind(), stops.len()), (PropKind::Vec3, 2));
    assert_eq!(stops.vec3(1), Some(Vec3::new(2.0, 2.0, 2.0)));
    assert_eq!(stops.vec3(2), None, "past the list");
    assert_eq!(stops.f32(0), None, "another element type");
    let names = p.get_list("names").unwrap();
    assert_eq!((names.str(0), names.str(1)), (Some("a"), Some("bc")));
    // (A path has points in a list of places, and in no other.)
    let points = |l| trino_core::path::PathPoints::count(&l);
    assert_eq!((points(stops), points(names)), (2, 0));
    let gates = p.get_list("gates").unwrap();
    assert_eq!((gates.entity(0), gates.entity(1)), (Some(0), Some(5)));
    assert!(p.get_list("empty").unwrap().is_empty());
    assert_eq!(sec.props(5).unwrap().get_bool("open"), Some(false));
    // Every field, in authored order, and the generic read.
    let keys: Vec<&str> = p.fields().map(|(k, _)| k).collect();
    assert_eq!(keys.len(), 14);
    assert_eq!(&keys[..3], ["speed", "laps", "loop"]);
    assert_eq!(p.get("target"), Some(PropValue::Entity(Some(5))));
    assert_eq!(
        sec.iter().map(|p| p.node()).collect::<Vec<_>>(),
        [2, 5],
        "ascending by node"
    );
}

#[test]
fn a_getter_is_strict_about_the_type_and_the_key() {
    let bytes = sample();
    let p = PropsSection::new(&bytes).props(2).unwrap();
    assert_eq!(p.get_i32("speed"), None, "an f32 is not an i32");
    assert_eq!(p.get_f32("laps"), None, "an i32 is not an f32");
    assert_eq!(p.get_ref("model"), None, "an asset is not a reference");
    assert_eq!(p.get_bool("laps"), None);
    assert_eq!(p.get_str("missing"), None);
    assert!(p.get_list("speed").is_none());
}

#[test]
fn the_first_of_two_equal_keys_wins() {
    let bytes = props_section(&[(0, "x", vec![("k", PropV::I32(1)), ("k", PropV::I32(2))])]);
    assert_eq!(
        PropsSection::parse(&bytes).unwrap_err(),
        PropsError::BadField
    );
    assert_eq!(
        PropsSection::new(&bytes).props(0).unwrap().get_i32("k"),
        Some(1)
    );
}

#[test]
fn validate_rejects_non_finite_floats_empty_kind_and_duplicate_keys() {
    for bad in [
        props_section(&[(0, "", vec![])]),
        props_section(&[(0, "x", vec![("", PropV::I32(1))])]),
        props_section(&[(0, "x", vec![("a", PropV::F32(f32::NAN))])]),
        props_section(&[(0, "x", vec![("a", PropV::F32(f32::INFINITY))])]),
        props_section(&[(0, "x", vec![("a", PropV::Vec2([0.0, f32::NAN]))])]),
        props_section(&[(
            0,
            "x",
            vec![("a", PropV::Vec3([0.0, 0.0, f32::NEG_INFINITY]))],
        )]),
        props_section(&[(
            0,
            "x",
            vec![("a", PropV::List(PropKind::F32, vec![PropV::F32(f32::NAN)]))],
        )]),
        props_section(&[(
            0,
            "x",
            vec![(
                "a",
                PropV::List(PropKind::Vec2, vec![PropV::Vec2([f32::INFINITY, 0.0])]),
            )],
        )]),
        props_section(&[(
            0,
            "x",
            vec![(
                "a",
                PropV::List(PropKind::Vec3, vec![PropV::Vec3([0.0, f32::NAN, 0.0])]),
            )],
        )]),
        props_section(&[(0, "x", vec![("k", PropV::I32(1)), ("k", PropV::I32(2))])]),
    ] {
        assert!(PropsSection::parse(&bad).is_err(), "accepted bad section");
    }
}

#[test]
fn out_of_range_entry_node_is_clamped_and_never_panics_baked_node() {
    // Two-node v11 blob whose props entry claims node 5: unvalidated reads
    // must skip it so `baked.node(p.node())` can never panic.
    let two = vec![TscnNode::new("a"), TscnNode::new("b")];
    let bad = props_section(&[(5, "warp", vec![("n", PropV::I32(1))])]);
    let blob = tscn_with(&env(), &two, Some(&bad));
    let scene = BakedScene::parse(blob).unwrap();
    assert_eq!(scene.validate_props().unwrap_err(), SceneError::BadProps);
    assert!(scene.props_section().entry(0).is_none());
    assert!(scene.props_section().iter().next().is_none());
    assert!(scene.props(5).is_none());
    for p in scene.props_section().iter() {
        let _ = scene.node(p.node());
    }
}

#[test]
fn overlapping_lists_and_unused_payload_words_are_refused() {
    // Two lists over the same words: the writer lays lists one after the
    // other, so the second must start where the first ended.
    let two = props_section(&[(
        0,
        "x",
        vec![
            (
                "a",
                PropV::List(PropKind::I32, vec![PropV::I32(1), PropV::I32(2)]),
            ),
            ("b", PropV::List(PropKind::I32, vec![PropV::I32(3)])),
        ],
    )]);
    assert!(PropsSection::parse(&two).is_ok());
    let mut alias = two.clone();
    // Field `b`'s first word (its `a`): point it back at word 0.
    let at = PROPS_HEADER + PROPS_ENTRY_BYTES + PROPS_FIELD_BYTES + 8;
    alias[at..at + 4].copy_from_slice(&0u32.to_le_bytes());
    assert_eq!(
        PropsSection::parse(&alias).unwrap_err(),
        PropsError::BadField
    );
    // A scalar's unused payload word (an `i32` uses `a` only).
    let one = props_section(&[(0, "x", vec![("n", PropV::I32(7))])]);
    let mut pad = one.clone();
    let at = PROPS_HEADER + PROPS_ENTRY_BYTES + 12;
    pad[at] = 1;
    assert_eq!(PropsSection::parse(&pad).unwrap_err(), PropsError::BadField);
}

#[test]
fn a_key_or_kind_over_255_bytes_is_refused_and_skipped_by_the_reader() {
    let long = "k".repeat(256);
    let key = props_section(&[(
        0,
        "x",
        vec![(long.as_str(), PropV::I32(1)), ("ok", PropV::I32(2))],
    )]);
    assert_eq!(PropsSection::parse(&key).unwrap_err(), PropsError::BadField);
    let p = PropsSection::new(&key).props(0).unwrap();
    assert_eq!(p.get_i32(&long), None, "the long key is skipped");
    assert_eq!(p.get_i32("ok"), Some(2));
    let kind = props_section(&[(0, long.as_str(), vec![])]);
    assert_eq!(
        PropsSection::parse(&kind).unwrap_err(),
        PropsError::BadEntry
    );
    assert!(PropsSection::new(&kind).props(0).is_none());
    let max = "k".repeat(255);
    assert!(
        PropsSection::parse(&props_section(&[(
            0,
            max.as_str(),
            vec![(max.as_str(), PropV::I32(1))]
        )]))
        .is_ok()
    );
}

#[test]
fn the_empty_section_has_no_props() {
    assert!(PropsSection::EMPTY.props(0).is_none());
    assert!(PropsSection::EMPTY.is_empty());
    assert_eq!(PropsSection::parse(&[]).unwrap_err(), PropsError::Truncated);
}

#[test]
fn a_truncated_section_is_refused_at_every_length() {
    let bytes = sample();
    for cut in 0..bytes.len() {
        assert!(
            PropsSection::parse_for(&bytes[..cut], 6).is_err(),
            "cut at {cut} of {}",
            bytes.len()
        );
    }
    let mut longer = bytes.clone();
    longer.push(0);
    assert!(PropsSection::parse_for(&longer, 6).is_err());
}

#[test]
fn indices_and_references_past_the_scene_are_refused() {
    let bytes = sample();
    assert!(PropsSection::parse_for(&bytes, 6).is_ok());
    // Node 5 and the reference to it need six nodes.
    assert_eq!(
        PropsSection::parse_for(&bytes, 5).unwrap_err(),
        PropsError::BadRef
    );
    // A reference past the nodes, alone, and inside a list.
    let one = props_section(&[(0, "x", vec![("t", PropV::Entity(9))])]);
    assert_eq!(
        PropsSection::parse_for(&one, 9).unwrap_err(),
        PropsError::BadRef
    );
    assert!(PropsSection::parse_for(&one, 10).is_ok());
    let list = props_section(&[(
        0,
        "x",
        vec![("l", PropV::List(PropKind::Entity, vec![PropV::Entity(3)]))],
    )]);
    assert_eq!(
        PropsSection::parse_for(&list, 3).unwrap_err(),
        PropsError::BadRef
    );
}

#[test]
fn out_of_order_entries_bad_text_and_bad_bools_are_refused() {
    let back = props_section(&[(3, "a", vec![]), (2, "b", vec![])]);
    assert_eq!(
        PropsSection::parse(&back).unwrap_err(),
        PropsError::BadEntry
    );
    let text = props_section(&[(0, "ok", vec![("k", PropV::Str("fine"))])]);
    let mut bad = text.clone();
    let last = bad.len() - 1;
    bad[last] = 0xff; // not UTF-8
    assert_eq!(
        PropsSection::parse(&bad).unwrap_err(),
        PropsError::BadString
    );
    let flag = props_section(&[(0, "x", vec![("b", PropV::Bool(true))])]);
    let mut bad = flag.clone();
    bad[PROPS_HEADER + PROPS_ENTRY_BYTES + 8] = 2;
    assert_eq!(PropsSection::parse(&bad).unwrap_err(), PropsError::BadField);
    // A tag that is no type.
    let mut bad = flag;
    bad[PROPS_HEADER + PROPS_ENTRY_BYTES + 6] = 0x7f;
    assert_eq!(PropsSection::parse(&bad).unwrap_err(), PropsError::BadField);
}

/// Read everything a section offers (a damaged one included).
fn exercise(sec: &PropsSection) {
    for node in 0..8 {
        let _ = sec.props(node);
    }
    for p in sec.iter() {
        let _ = (p.node(), p.kind(), p.len());
        for (_, v) in p.fields() {
            if let PropValue::List(l) = v {
                for i in 0..l.len().min(64) {
                    let _ = (l.i32(i), l.str(i), l.vec3(i), l.entity(i), l.color(i));
                }
            }
        }
        for key in ["speed", "stops", "names", "target", "label"] {
            let _ = (p.get(key), p.get_str(key), p.get_list(key), p.get_ref(key));
        }
    }
}

#[test]
fn damaged_counts_and_offsets_never_panic() {
    let good = sample();
    let words = PROPS_HEADER + 2 * PROPS_ENTRY_BYTES + 14 * PROPS_FIELD_BYTES;
    for at in (0..words).step_by(4) {
        for v in [0u32, 1, 7, 0xffff, 0x7fff_ffff, 0xffff_ffff] {
            let mut b = good.clone();
            b[at..at + 4].copy_from_slice(&v.to_le_bytes());
            let _ = PropsSection::parse_for(&b, 6);
            exercise(&PropsSection::new(&b));
        }
    }
    for i in 0..good.len() {
        let mut b = good.clone();
        b[i] ^= 0xff;
        let _ = PropsSection::parse_for(&b, 6);
        exercise(&PropsSection::new(&b));
    }
}

#[test]
fn a_huge_list_count_does_not_overflow_or_allocate() {
    let bytes = props_section(&[(
        0,
        "x",
        vec![(
            "l",
            PropV::List(PropKind::Vec3, vec![PropV::Vec3([0.0; 3])]),
        )],
    )]);
    let mut b = bytes.clone();
    // The list's count: field `b`, after the key, the tag and `a`.
    let at = PROPS_HEADER + PROPS_ENTRY_BYTES + 12;
    b[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(PropsSection::parse(&b).unwrap_err(), PropsError::BadField);
    let l = PropsSection::new(&b)
        .props(0)
        .unwrap()
        .get_list("l")
        .unwrap();
    assert_eq!(l.vec3(0), Some(Vec3::ZERO));
    assert_eq!(l.vec3(u32::MAX as usize), None);
    assert_eq!(l.vec3(usize::MAX), None);
}

// ---- inside a TSCN blob ---------------------------------------------------

fn env() -> TscnEnv {
    TscnEnv {
        clear: [1, 2, 3],
        camera: Camera3::default(),
        light: DEFAULT_LIGHT,
    }
}

fn nodes() -> Vec<TscnNode> {
    ["a", "b", "c", "d", "e", "f"]
        .into_iter()
        .map(TscnNode::new)
        .collect()
}

#[test]
fn a_baked_scene_reads_its_nodes_props() {
    let section = sample();
    let blob = tscn_with(&env(), &nodes(), Some(&section));
    let scene = BakedScene::parse(blob).unwrap();
    assert_eq!(scene.validate_props(), Ok(()));
    assert_eq!(scene.version(), TSCN_PROPS_VERSION);
    assert_eq!(scene.node_count(), 6);
    assert_eq!(scene.props_section().bytes(), &section[..]);
    let p = scene.props(2).unwrap();
    assert_eq!((p.kind(), p.get_f32("speed")), ("patrol", Some(1.5)));
    // The reference names a node the scene reads back by the same index.
    let target = p.get_ref("target").unwrap();
    assert_eq!(scene.node(target).name, "f");
    assert_eq!(scene.props(target).unwrap().kind(), "door");
    assert!(scene.props(0).is_none() && scene.props(99).is_none());
    // The other readers of the blob still see the nodes.
    assert_eq!(scene.find("c").unwrap().name, "c");
    // A grouped scene's view reads them too.
    let view = trino_core::scene::TscnView::parse(blob).unwrap();
    assert_eq!(view.props(5).unwrap().get_bool("open"), Some(false));
}

#[test]
fn a_scene_without_props_has_no_props_section_and_costs_no_pointer() {
    let blob = tscn(&env(), &nodes());
    let scene = BakedScene::parse(blob).unwrap();
    assert_eq!(scene.version(), TSCN_VERSION);
    assert!(scene.props_section().is_empty());
    assert!(scene.props(0).is_none());
    // The same blob, with the props pointer left out, is shorter by exactly
    // that pointer: a scene that has none pays nothing.
    let with = tscn_with(&env(), &nodes(), Some(&props_section(&[])));
    assert_eq!(
        with.len() - blob.len(),
        trino_core::scene::TSCN_ENV_PROPS_BYTES + props_section(&[]).len()
    );
    assert!(BakedScene::parse(with).unwrap().props_section().is_empty());
}

#[test]
fn a_damaged_props_section_in_a_blob_reads_as_none_and_does_not_validate() {
    let leak = |v: Vec<u8>| -> &'static [u8] { Box::leak(v.into_boxed_slice()) };
    let section = sample();
    let good = tscn_with(&env(), &nodes(), Some(&section));
    let strings = TSCN_HEADER + TSCN_ENV_V11_BYTES + 6 * TSCN_NODE_BYTES;
    let pointer = TSCN_HEADER + TSCN_ENV_V11_BYTES - 8;
    let data_len = good.len() - strings;
    let at = u32::from_le_bytes(good[pointer..pointer + 4].try_into().unwrap()) as usize;
    assert_eq!(at + section.len(), data_len, "the section ends the blob");
    // The section's length past the end of the blob, and its offset: `parse`
    // does not look, the reader is empty and `validate_props` refuses.
    for (off, len) in [
        (at as u32, section.len() as u32 + 1),
        (u32::MAX, 16),
        (at as u32, u32::MAX),
        (data_len as u32, 16),
    ] {
        let mut b = good.to_vec();
        b[pointer..pointer + 4].copy_from_slice(&off.to_le_bytes());
        b[pointer + 4..pointer + 8].copy_from_slice(&len.to_le_bytes());
        let scene = BakedScene::parse(leak(b)).unwrap();
        assert_eq!(
            scene.validate_props().unwrap_err(),
            SceneError::BadProps,
            "offset {off}, length {len}"
        );
        assert!(scene.props_section().is_empty() && scene.props(2).is_none());
        assert_eq!(scene.find("c").unwrap().name, "c", "the nodes still read");
    }
    // Truncated: the blob cut inside the section.
    for cut in [1, 20, section.len() - 1] {
        let b = good[..good.len() - cut].to_vec();
        let scene = BakedScene::parse(leak(b)).unwrap();
        assert_eq!(scene.validate_props().unwrap_err(), SceneError::BadProps);
        assert!(scene.props(2).is_none(), "cut {cut}");
    }
    // A reference to a node the scene doesn't have: six nodes, node 9.
    // `parse` leaves the section to its readers and `validate_props` says
    // it is not sound; the reader never hands back an index past the nodes.
    let far = props_section(&[(0, "x", vec![("t", PropV::Entity(9))])]);
    let blob = tscn_with(&env(), &nodes(), Some(&far));
    let scene = BakedScene::parse(blob).unwrap();
    assert_eq!(
        scene.validate_props().unwrap_err(),
        SceneError::BadProps,
        "a reference out of range"
    );
    assert_eq!(scene.props(0).unwrap().get_ref("t"), None);
    assert_eq!(
        trino_core::scene::TscnView::parse(blob)
            .unwrap()
            .validate_props()
            .unwrap_err(),
        SceneError::BadProps
    );
    // An entry for a node that doesn't exist.
    let ghost = props_section(&[(6, "x", vec![])]);
    let blob = tscn_with(&env(), &nodes(), Some(&ghost));
    let scene = BakedScene::parse(blob).unwrap();
    assert_eq!(scene.validate_props().unwrap_err(), SceneError::BadProps);
    // Cut inside the section's own parts: parse accepts what the pointer
    // allows, validate refuses, no read panics.
    let mut cut = good.to_vec();
    let len_at = pointer + 4;
    cut[len_at..len_at + 4].copy_from_slice(&10u32.to_le_bytes());
    let scene = BakedScene::parse(leak(cut)).unwrap();
    assert_eq!(scene.validate_props().unwrap_err(), SceneError::BadProps);
    assert!(scene.props(2).is_none());
    // The sound blob validates.
    assert_eq!(BakedScene::parse(good).unwrap().validate_props(), Ok(()));
    // A scene without props validates (nothing to check).
    let plain = BakedScene::parse(tscn(&env(), &nodes())).unwrap();
    assert_eq!(plain.validate_props(), Ok(()));
    // A v11 blob cut before its pointer is truncated, not a panic.
    for cut in 0..TSCN_HEADER + TSCN_ENV_V11_BYTES {
        assert!(BakedScene::parse(leak(good[..cut].to_vec())).is_err());
    }
}

/// `SceneNode` and `Entity` did not grow for the props: the data lives in
/// the section. Submeshes (#177) did grow them, by the sizes asserted below
/// (the `entity layout` step reports the same sizes on the N64).
#[test]
fn scene_node_and_entity_have_the_sizes_the_adrs_list() {
    #[cfg(target_pointer_width = "64")]
    {
        // Measured on `main` before the props and again on the physics 2.2
        // base (where `Solid` grew from 28 to 44 bytes, which neither holds):
        // the ADR 0049 table has Entity's 344. Issue #177 (ADR 0059) added
        // `ModelParams::submesh` (136 to 140 bytes: one byte, three of padding)
        // and `SceneNode::surfaces` (a thin pointer), so a node is 400 and an
        // entity, which holds one `ModelParams`, 352.
        // Issue #186 (ADR 0066): `uv_scroll` and `flags`, four bytes more
        // (one of them was padding).
        // Issue #372 (ADR 0128): a painted instance's mask id, on the host
        // and the Web alone (a console's node has no such field), so a
        // node is 408 and an entity 360.
        assert_eq!(size_of::<trino_core::ModelParams>(), 144);
        assert_eq!(size_of::<trino_core::SceneNode>(), 408);
        assert_eq!(size_of::<trino_core::Entity>(), 360);
    }
}

/// Issue #325: several blocks on a node, in the section's order, one of them
/// disabled; found by node, and by kind and which of it.
#[test]
fn a_nodes_blocks_are_read_in_order() {
    let block = |node, kind, n| (node, kind, vec![("n", PropV::I32(n))]);
    let mut bytes = props_section(&[
        block(1, "door", 0),
        block(4, "door", 1),
        block(4, "step", 2),
        block(4, "door", 3),
        block(4, "door", 4),
        block(9, "step", 5),
    ]);
    // The third `door` of node 4 is off: the top bit of its kind's length.
    let at = PROPS_HEADER + 4 * PROPS_ENTRY_BYTES + 11;
    bytes[at] |= 0x80;
    let sec = PropsSection::parse_for(&bytes, 10).unwrap();
    let read = |node| -> Vec<(i32, bool)> {
        let blocks = sec.blocks(node);
        blocks
            .map(|p| (p.get_i32("n").unwrap(), p.enabled()))
            .collect()
    };
    assert_eq!(read(1), [(0, true)]);
    assert_eq!(read(4), [(1, true), (2, true), (3, true), (4, false)]);
    assert_eq!(read(9), [(5, true)]);
    for none in [0, 2, 5, 10, usize::MAX] {
        assert_eq!(read(none), []);
        assert!(sec.props(none).is_none());
    }
    assert_eq!(sec.props(4).unwrap().get_i32("n"), Some(1), "the first");
    let nth = |kind, nth| sec.block(4, kind, nth).and_then(|p| p.get_i32("n"));
    assert_eq!(
        ["door", "step", "gate"].map(|k| [0, 1, 2, 3].map(|i| nth(k, i))),
        [
            [Some(1), Some(3), Some(4), None],
            [Some(2), None, None, None],
            [None; 4]
        ]
    );
    assert_eq!(sec.block(4, "door", 2).unwrap().kind(), "door");
    // One whose kind is damaged is skipped, and hides none after it.
    let at = PROPS_HEADER + 2 * PROPS_ENTRY_BYTES + 4;
    bytes[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    let blocks = PropsSection::new(&bytes).blocks(4);
    assert_eq!(blocks.map(|p| p.get_i32("n").unwrap()).sum::<i32>(), 8);
}
