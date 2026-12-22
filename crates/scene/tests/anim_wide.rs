//! Animation graphs over a skeleton past 32 joints (issue #178, ADR 0055):
//! a layer mask names joints up to 127, bakes to `TANG` v4 (the wide words
//! after the binds) and plays on its joints, `check` accepts it, and a
//! graph over a console-sized skeleton still bakes the version it did.

use trino_core::ClipId;
use trino_core::anim::{AnimGraph, AnimGraphInstance, JointMask};
use trino_scene::anim::{self, AnimGraphDef, ClipFacts, Joint, Level};

const JOINTS: usize = 70;

fn clips() -> Vec<ClipFacts> {
    ["idle", "wave", "sway"]
        .iter()
        .map(|n| ClipFacts {
            id: ClipId::from_name(n),
            duration: 1.0,
            looping: true,
            events: None,
            root: None,
            feet: None,
        })
        .collect()
}

/// A chain `b0 -> b1 -> ... -> b69`.
fn chain(n: usize) -> Vec<Joint> {
    let names: Vec<String> = (0..n).map(|j| format!("b{j}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let parents: Vec<Option<usize>> = (0..n).map(|j| j.checked_sub(1)).collect();
    Joint::list(&names, &parents)
}

fn graph(mask: &str) -> AnimGraphDef {
    AnimGraphDef::from_ron(&format!(
        r#"AnimGraph(
    version: 2,
    model: "models/tentacle",
    params: {{ "w": Float(0.0) }},
    states: {{ "idle": Clip(clip: "idle") }},
    layers: [
        (name: "wave", mask: {mask}, weight: "w",
         states: {{ "wave": Clip(clip: "wave") }}),
        (name: "sway", mode: Additive, weight: 0.5,
         states: {{ "sway": Clip(clip: "sway") }}),
    ],
)"#
    ))
    .unwrap()
}

fn version(tang: &[u8]) -> u32 {
    u32::from_le_bytes(tang[4..8].try_into().unwrap())
}

#[test]
fn a_mask_past_joint_31_bakes_v4_and_plays_on_its_joints() {
    let j = chain(JOINTS);
    let def = graph("[\"b40/*\"]");
    let issues = anim::check_with(&def, Some(&clips()), Some(&j), &|_| true);
    assert!(issues.iter().all(|i| i.level != Level::Error), "{issues:?}");
    let tang = anim::to_tang_with(&def, &clips(), Some(&j), &|_| true).unwrap();
    assert_eq!(version(&tang), 4);
    let g = AnimGraph::parse(&tang).unwrap();
    let w = g.param_named("w").unwrap();
    let mut i = AnimGraphInstance::new(&g);
    i.set_float(w, 1.0);
    for _ in 0..6 {
        i.update(&g, 1.0 / 60.0);
    }
    let pose = i.pose(&g);
    let mask = pose.layers[1].mask;
    // b40..b69 on, everything below off, through all four words.
    assert!((40..JOINTS).all(|k| mask.has(k)), "{mask:?}");
    assert!((0..40).all(|k| !mask.has(k)), "{mask:?}");
    assert!(!mask.has(JOINTS));
    assert_eq!(mask.count() as usize, JOINTS - 40);
    // The empty mask of the other layer is every joint, 128 of them.
    assert_eq!(pose.layers[2].mask, JointMask::ALL);
}

/// Names the picker and the file keep: bit `j` of the mask is joint `j`
/// to the last one the tier holds.
#[test]
fn the_mask_helpers_reach_joint_127() {
    let j = chain(128);
    let bits = anim::mask_bits(&["b127".to_string()], &j).unwrap();
    assert_eq!(bits, 1u128 << 127);
    assert_eq!(
        anim::mask_bits(&["b100/*".to_string()], &j)
            .unwrap()
            .count_ones(),
        28
    );
    let mut mask = Vec::new();
    anim::mask_toggle(&mut mask, &j, 127, false);
    assert_eq!(mask.len(), 127, "every joint but the last");
    anim::mask_toggle(&mut mask, &j, 127, false);
    assert!(mask.is_empty());
    // One past the tier is an error that says what the mask holds.
    let too_many = chain(129);
    let err = anim::mask_bits(&["b128".to_string()], &too_many).unwrap_err();
    assert!(err.contains("128"), "{err}");
}

#[test]
fn a_console_sized_skeleton_keeps_its_old_version() {
    let j = chain(30);
    let def = graph("[\"b20/*\"]");
    let tang = anim::to_tang_with(&def, &clips(), Some(&j), &|_| true).unwrap();
    assert!(version(&tang) < 4, "v{}", version(&tang));
    let g = AnimGraph::parse(&tang).unwrap();
    let mut i = AnimGraphInstance::new(&g);
    i.update(&g, 1.0 / 60.0);
    assert!(i.pose(&g).layers[1].mask.has(29));
    // A wide model with no layers writes no wide table either.
    let plain = AnimGraphDef::from_ron(
        r#"AnimGraph(version: 2, model: "models/tentacle", params: {},
            states: { "idle": Clip(clip: "idle") })"#,
    )
    .unwrap();
    let tang = anim::to_tang_with(&plain, &clips(), Some(&chain(JOINTS)), &|_| true).unwrap();
    assert!(version(&tang) < 4);
    AnimGraph::parse(&tang).unwrap();
}

/// A v4 blob cut anywhere is refused, never played (the wide table is
/// bounds-checked like the rest of the blob).
#[test]
fn a_truncated_v4_blob_is_refused() {
    let j = chain(JOINTS);
    let tang = anim::to_tang_with(&graph("[\"b50/*\"]"), &clips(), Some(&j), &|_| true).unwrap();
    assert_eq!(version(&tang), 4);
    assert!(AnimGraph::parse(&tang).is_ok());
    for cut in (0..tang.len()).step_by(7) {
        let _ = AnimGraph::parse(&tang[..cut]); // must not panic
    }
    assert!(AnimGraph::parse(&tang[..tang.len() - 1]).is_err());
    // The wide table's three words per mask: drop one and the length is wrong.
    assert!(AnimGraph::parse(&tang[..tang.len() - 4]).is_err());
}

/// One graph over two wide rigs (`TANG` v3 binds): each bind's masks are
/// resolved against its own joints, joints past 31 included, and the tables
/// a crowd plays from carry the same wide masks.
#[test]
fn bound_wide_rigs_resolve_their_own_masks() {
    use trino_core::anim::{GraphSource, GraphTables};
    use trino_core::mem::Arena;
    use trino_scene::anim::BoundModel;
    let def = AnimGraphDef::from_ron(
        r#"AnimGraph(
    version: 3,
    model: "models/tentacle",
    models: ["models/tentacle_long"],
    params: { "w": Float(1.0) },
    states: { "idle": Clip(clip: "idle") },
    layers: [(name: "wave", mask: ["b60/*"], weight: "w",
              states: { "wave": Clip(clip: "wave") })],
)"#,
    )
    .unwrap();
    // The second rig has 20 more joints: b60 and everything under it is
    // 20 joints more of a mask.
    let (own, long) = (chain(JOINTS), chain(JOINTS + 20));
    let long_clips = clips();
    let bound = [BoundModel {
        path: "models/tentacle_long".into(),
        clips: &long_clips,
        joints: Some(&long),
    }];
    let tang = anim::to_tang_bound(&def, &clips(), Some(&own), &bound, &|_| true).unwrap();
    assert_eq!(version(&tang), 4);
    let g = AnimGraph::parse(&tang).unwrap();
    let of = |g: &AnimGraph| g.layer(1).mask;
    assert_eq!(of(&g).count() as usize, JOINTS - 60);
    let other = trino_core::asset_id("models/tentacle_long");
    let t = g.for_model(other).unwrap();
    assert_eq!(of(&t).count() as usize, JOINTS + 20 - 60);
    assert!(of(&t).has(89) && !of(&g).has(89));
    // Decoded to tables, the same masks.
    let mut memory = vec![std::mem::MaybeUninit::uninit(); GraphTables::bytes_for(&t)];
    let arena = Arena::new(&mut memory);
    let tables = GraphTables::decode_in(&t, &arena).unwrap();
    assert_eq!(GraphSource::layer(&tables, 1).mask, of(&t));
}
