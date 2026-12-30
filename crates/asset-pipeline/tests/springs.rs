//! Bake tests for spring joints (TMDL `SPRG`, issue #399, ADR 0114).

use trino_asset_pipeline::manifest::{Manifest, Platform};
use trino_asset_pipeline::model::{
    JointData, MeshData, ModelOptions, SkeletonData, Trs, apply_clip_meta,
};
use trino_core::Vec3;
use trino_core::anim::springs::SpringCollider;
use trino_core::render3d::{Mesh, tmdl_section};

const SPRINGS: &str = r#"
[models.hero.springs]
coat = { chain = "cloth_*", stiffness = 0.6, gravity = 0.3, drag = 0.4, radius = 2.0, collide = ["legs", "head"] }
tail = { chain = ["tail_1", "tail_2"] }

[models.hero.colliders]
legs = [{ capsule = ["hip", "knee"], radius = 8.0 }, { capsule = ["knee", "hip"], radius = 7.0 }]
head = [{ sphere = "hip", radius = 9.0, offset = [1.0, 12.0, -3.0] }]
"#;

fn manifest(extra: &str) -> Result<Manifest, toml::de::Error> {
    toml::from_str(&format!(
        "version = 1\n[models.hero]\nfile = \"models/hero.glb\"\n{extra}"
    ))
}

fn options(extra: &str, platform: Platform) -> ModelOptions {
    manifest(extra).unwrap().models["hero"].options_for(platform, "hero")
}

/// A hip with a knee, two strips of cloth (of 2 and 3 joints) and a tail that
/// ends in a socket.
fn rig() -> MeshData {
    let joints: [(&str, i32, [f32; 3]); 10] = [
        ("hip", -1, [0.0, 1.0, 0.0]),
        ("knee", 0, [0.0, -0.45, 0.0]),
        ("cloth_l_1", 0, [0.1, 0.0, -0.1]),
        ("cloth_r_1", 0, [-0.1, 0.0, -0.1]),
        ("cloth_l_2", 2, [0.0, -0.2, 0.0]),
        ("cloth_r_2", 3, [0.0, -0.2, 0.0]),
        ("cloth_l_3", 4, [0.0, -0.1, 0.0]),
        ("tail_1", 0, [0.0, 0.0, -0.2]),
        ("tail_2", 7, [0.0, 0.0, -0.3]),
        ("socket", 8, [0.0, 0.1, 0.0]),
    ];
    MeshData {
        joint_names: joints.iter().map(|j| j.0.into()).collect(),
        positions: vec![[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.0, 0.1, 0.0]],
        normals: vec![[0.0, 0.0, 1.0]; 3],
        colors: vec![[200, 200, 200, 255]; 3],
        indices: vec![0, 1, 2],
        skeleton: Some(SkeletonData {
            joint_of_vertex: vec![0, 1, 2],
            joints: joints
                .iter()
                .map(|&(_, parent, t)| JointData {
                    parent,
                    inverse_bind: [
                        [1.0, 0.0, 0.0, 0.0],
                        [0.0, 1.0, 0.0, 0.0],
                        [0.0, 0.0, 1.0, 0.0],
                    ],
                    rest: Trs {
                        t,
                        r: [0.0, 0.0, 0.0, 1.0],
                        s: [1.0; 3],
                    },
                })
                .collect(),
            clips: Vec::new(),
        }),
        ..MeshData::default()
    }
}

fn bake(extra: &str, platform: Platform) -> Result<Vec<u8>, String> {
    let mut data = rig();
    let options = options(extra, platform);
    if options.mirror_x {
        data.mirror_x();
    }
    apply_clip_meta(&mut data, &options)?;
    data.encode().map_err(|e| e.to_string())
}

fn error(extra: &str) -> String {
    bake(extra, Platform::Pc).expect_err(extra)
}

#[test]
fn chains_and_colliders_reach_the_engine() {
    let blob = bake(SPRINGS, Platform::Pc).unwrap();
    let mesh = Mesh::from_tmdl(&blob).unwrap().with_markers(&blob);
    let rig = mesh.spring_rig().expect("a SPRG section");
    // By name: the pattern's two strips, then the tail.
    let chains: Vec<_> = rig.chains().collect();
    let joints: Vec<&[u8]> = chains.iter().map(|c| c.joints()).collect();
    assert_eq!(joints, [&[2u8, 4, 6][..], &[3, 5], &[7, 8]]);
    assert_eq!(rig.moving_joints(), 7);
    assert_eq!(rig.collider_count(), 3);
    // Groups by name: the head's sphere first, then the legs.
    assert_eq!(chains[0].collider_mask, 0b111);
    assert_eq!(chains[2].collider_mask, 0);
    let close = |a: f32, b: f32| (a - b).abs() < 1e-6;
    assert!(close(chains[0].radius, 0.02) && close(chains[0].drag, 0.4));
    assert!(close(chains[2].stiffness, 1.0) && close(chains[2].drag, 0.5));
    let Some(SpringCollider::Sphere {
        joint: 0,
        offset,
        radius,
    }) = rig.collider(0)
    else {
        panic!("{:?}", rig.collider(0));
    };
    assert!(close(radius, 0.09) && close(offset.x, 0.01) && close(offset.z, -0.03));
    assert!(matches!(
        rig.collider(2),
        Some(SpringCollider::Capsule { joint_a: 1, joint_b: 0, radius, .. }) if close(radius, 0.07)
    ));
    // A length per link; a tip with nothing under it goes on as far again,
    // and one with a single child ends there.
    assert!(close(chains[0].segment(0).length, 0.2));
    assert!(close(chains[0].segment(1).length, 0.1));
    assert!(close(chains[0].segment(2).length, 0.1));
    assert_eq!(chains[0].segment(2).axis, Vec3::new(0.0, -1.0, 0.0));
    assert!(close(chains[2].segment(1).length, 0.1));
    assert_eq!(chains[2].segment(1).axis, Vec3::new(0.0, 1.0, 0.0));
}

#[test]
fn only_a_model_that_asks_changes_and_never_on_the_n64() {
    let plain = bake("", Platform::Pc).unwrap();
    assert!(tmdl_section(&plain, b"SPRG").is_none());
    for platform in [Platform::Pc, Platform::Web, Platform::N3ds] {
        let blob = bake(SPRINGS, platform).unwrap();
        assert!(tmdl_section(&blob, b"SPRG").is_some(), "{platform:?}");
        // Everything before the section is the same bytes.
        assert_eq!(blob, bake(SPRINGS, platform).unwrap());
    }
    assert_eq!(bake(SPRINGS, Platform::N64).unwrap(), plain);
}

#[test]
fn mirror_x_mirrors_the_springs() {
    let mirrored = format!("mirror_x = true\n{SPRINGS}");
    let blob = bake(&mirrored, Platform::Pc).unwrap();
    let mesh = Mesh::from_tmdl(&blob).unwrap().with_markers(&blob);
    let rig = mesh.spring_rig().unwrap();
    let Some(SpringCollider::Sphere { offset, .. }) = rig.collider(0) else {
        panic!("{:?}", rig.collider(0));
    };
    assert!((offset.x + 0.01).abs() < 1e-6 && (offset.y - 0.12).abs() < 1e-6);
    // Mirrored after they were resolved: the same thing.
    let mut late = rig_with_springs();
    late.mirror_x();
    assert_eq!(late.encode().unwrap(), blob);
}

fn rig_with_springs() -> MeshData {
    let mut data = rig();
    apply_clip_meta(&mut data, &options(SPRINGS, Platform::Pc)).unwrap();
    data
}

#[test]
fn a_wrong_name_says_what_there_is() {
    let e = error("springs.a = { chain = [\"tail_1\", \"tial_2\"] }");
    assert!(
        e.contains("springs.a") && e.contains("`tial_2`") && e.contains("tail_2, socket"),
        "{e}"
    );
    let e = error("springs.a = { chain = \"hair_*\" }");
    assert!(e.contains("`hair_*`") && e.contains("cloth_l_1"), "{e}");
    let e = error("springs.a = { chain = \"tail_*\", collide = [\"legs\"] }\ncolliders.arms = []");
    assert!(
        e.contains("no colliders `legs`") && e.contains("arms"),
        "{e}"
    );
    let e = error(
        "springs.a = { chain = \"tail_*\" }\ncolliders.b = [{ sphere = \"haed\", radius = 1.0 }]",
    );
    assert!(
        e.contains("colliders.b") && e.contains("`haed`") && e.contains("knee"),
        "{e}"
    );
}

#[test]
fn chains_the_engine_cannot_move_are_errors() {
    let chain = |s: &str| error(&format!("springs.a = {{ {s} }}"));
    assert!(chain("chain = [\"tail_2\", \"tail_1\"]").contains("root to tip"));
    assert!(chain("chain = []").contains("at least one joint"));
    // The hip has a knee, strips and a tail under it.
    assert!(chain("chain = \"*\"").contains("branches at `hip`"));
    assert!(chain("chain = [\"knee\"]").contains("where `knee` points"));
    assert!(chain("chain = \"tail_*\", drag = 1.5").contains("drag = 1.5"));
    assert!(chain("chain = \"tail_*\", stiffness = nan").contains("stiffness"));
    assert!(chain("chain = \"tail_*\", radius = -1.0").contains("radius"));
    let e = error(
        "springs.a = { chain = \"tail_*\" }\nsprings.b = { chain = [\"tail_1\", \"tail_2\"] }",
    );
    assert!(e.contains("already in springs.a"), "{e}");
    let e = error("springs.a = { chain = [\"tail_1\"] }\nsprings.b = { chain = [\"tail_2\"] }");
    assert!(e.contains("hangs from `tail_1`"), "{e}");
    // A key that is no key.
    assert!(manifest("springs.a = { chain = \"tail_*\", stifness = 1.0 }").is_err());
    assert!(manifest("colliders.a = [{ sphere = \"hip\", raduis = 1.0 }]").is_err());
}
