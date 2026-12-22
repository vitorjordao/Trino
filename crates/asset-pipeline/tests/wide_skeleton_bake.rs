//! The PC and Web skeleton tier at bake time (issue #178, ADR 0054): a model
//! of 65 joints and four weights per vertex bakes for the PC and the Web
//! (`skinning = "smooth4"`), and the N64 and the 3DS refuse it with a message
//! that names the model, the limit and the variant key.

mod common;

use std::path::Path;

use common::*;
use trino_asset_pipeline::rig::{Binding, chain};
use trino_asset_pipeline::{ModelOptions, Platform, SkinBudget, bake_all, bake_model};
use trino_core::{AnimRef, ClipId, Mat34, Mesh, POSE_JOINTS};

const JOINTS: usize = 65;

/// A column on a `joints`-joint chain, skinned to four joints per vertex
/// (the joint under it and three around), with one clip that slides every
/// joint, as a glTF at `path`.
fn write_chain_gltf(path: &Path, joints: usize) {
    let sides = 6usize;
    let rings = joints; // a ring per joint
    let mut pos = Vec::new();
    let mut nrm = Vec::new();
    let mut jnt: Vec<u16> = Vec::new();
    let mut wts: Vec<f32> = Vec::new();
    for r in 0..rings {
        for s in 0..sides {
            let a = s as f32 / sides as f32 * std::f32::consts::TAU;
            pos.extend([a.cos() * 0.2, r as f32, a.sin() * 0.2]);
            nrm.extend([a.cos(), 0.0, a.sin()]);
            // Four joints: the ring's own and the three above it (clamped).
            let j = |k: usize| (r + k).min(joints - 1) as u16;
            jnt.extend([j(0), j(1), j(2), j(3)]);
            wts.extend([0.4, 0.3, 0.2, 0.1]);
        }
    }
    let mut idx: Vec<u16> = Vec::new();
    for r in 0..rings - 1 {
        for s in 0..sides {
            let a = (r * sides + s) as u16;
            let b = (r * sides + (s + 1) % sides) as u16;
            let (c, d) = (a + sides as u16, b + sides as u16);
            idx.extend([a, c, b, b, c, d]);
        }
    }
    let mut g = Gltf::new();
    let pos = g.f32s("VEC3", &pos);
    let nrm = g.f32s("VEC3", &nrm);
    let idx = g.u16s("SCALAR", &idx);
    let jnt = g.u16s("VEC4", &jnt);
    let wts = g.f32s("VEC4", &wts);
    let ibm: Vec<f32> = (0..joints)
        .flat_map(|j| {
            [
                1.0,
                0.0,
                0.0,
                0.0,
                0.0,
                1.0,
                0.0,
                0.0,
                0.0,
                0.0,
                1.0,
                0.0,
                0.0,
                -(j as f32),
                0.0,
                1.0,
            ]
        })
        .collect();
    let ibm = g.f32s("MAT4", &ibm);
    let times = g.f32s("SCALAR", &[0.0, 1.0]);
    // Joint j slides 0.05 * j along X in the clip's second key.
    let outputs: Vec<usize> = (1..joints)
        .map(|j| g.f32s("VEC3", &[0.0, 1.0, 0.0, 0.05 * j as f32, 1.0, 0.0]))
        .collect();
    // Joints are nodes 0..joints; the mesh node is the last one.
    let nodes: Vec<String> = (0..joints)
        .map(|j| {
            let kids = if j + 1 < joints {
                format!(", \"children\": [{}]", j + 1)
            } else {
                String::new()
            };
            let t = if j == 0 { 0.0 } else { 1.0 };
            format!("{{\"name\": \"j{j}\", \"translation\": [0.0, {t:?}, 0.0]{kids}}}")
        })
        .chain(["{\"name\": \"column\", \"mesh\": 0, \"skin\": 0}".to_string()])
        .collect();
    let skin_joints: Vec<String> = (0..joints).map(|j| j.to_string()).collect();
    let samplers: Vec<String> = outputs
        .iter()
        .map(|o| format!("{{\"input\": {times}, \"output\": {o}}}"))
        .collect();
    let channels: Vec<String> = (1..joints)
        .map(|j| {
            format!(
                "{{\"sampler\": {}, \"target\": {{\"node\": {j}, \"path\": \"translation\"}}}}",
                j - 1
            )
        })
        .collect();
    g.write(
        path,
        &format!(
            r#""scene": 0, "scenes": [{{"nodes": [0, {mesh}]}}],
"nodes": [{nodes}],
"skins": [{{"joints": [{sj}], "inverseBindMatrices": {ibm}}}],
"meshes": [{{"primitives": [{{"attributes": {{"POSITION": {pos}, "NORMAL": {nrm}, "JOINTS_0": {jnt}, "WEIGHTS_0": {wts}}}, "indices": {idx}}}]}}],
"animations": [{{"name": "slide", "samplers": [{samplers}], "channels": [{channels}]}}]"#,
            mesh = joints,
            nodes = nodes.join(","),
            sj = skin_joints.join(","),
            samplers = samplers.join(","),
            channels = channels.join(",")
        ),
    );
}

fn smooth4() -> ModelOptions {
    ModelOptions {
        smooth: true,
        weights: 4,
        // Plays once: a pose past its end holds the last frame.
        once: vec!["slide".into()],
        ..ModelOptions::default()
    }
}

#[test]
fn a_65_joint_four_weight_model_bakes_and_plays_its_clip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("column.gltf");
    write_chain_gltf(&path, JOINTS);
    let tmdl = bake_model(&path, &smooth4()).unwrap();
    let mesh = Mesh::from_tmdl(&tmdl).unwrap();
    assert_eq!(mesh.joint_count(), JOINTS);
    assert!(mesh.has_wide_skin(), "SKW4 baked");
    assert_eq!(mesh.clip_count(), 1);
    // Four weights per vertex, from the source: 0.4 / 0.3 / 0.2 / 0.1.
    let inf = mesh.influences(0);
    let w: Vec<f32> = inf.iter().map(|x| x.1).collect();
    assert!(
        (w[0] - 0.4).abs() < 0.01
            && (w[1] - 0.3).abs() < 0.01
            && (w[2] - 0.2).abs() < 0.01
            && (w[3] - 0.1).abs() < 0.01,
        "{w:?}"
    );
    assert_eq!(inf.map(|x| x.0), [0, 1, 2, 3]);
    // The clip reaches joints past 31: the last joint's skin matrix is
    // the sum of every slide above it.
    let clip = mesh.clip(0).unwrap();
    let mut out = [Mat34::IDENTITY; POSE_JOINTS];
    mesh.pose(Some(AnimRef::new(clip.id, clip.duration())), &mut out);
    let want = |j: usize| 0.05 * (j * (j + 1)) as f32 / 2.0;
    for j in [1, 31, 32, 64] {
        assert!(
            (out[j].m[0][3] - want(j)).abs() < 1e-2,
            "joint {j}: {} vs {}",
            out[j].m[0][3],
            want(j)
        );
    }
}

/// The rigid default on a wide skeleton keeps one joint per vertex, still
/// past 31: the old path, only wider.
#[test]
fn a_wide_skeleton_without_smooth_skinning_is_rigid() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("column.gltf");
    write_chain_gltf(&path, JOINTS);
    let tmdl = bake_model(&path, &ModelOptions::default()).unwrap();
    let mesh = Mesh::from_tmdl(&tmdl).unwrap();
    assert_eq!(mesh.joint_count(), JOINTS);
    assert!(!mesh.has_blend() && !mesh.has_wide_skin());
    assert_eq!(mesh.joint_of_vertex(6 * 40), 40);
}

#[test]
fn the_two_weight_smooth_mode_still_bakes_two() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("column.gltf");
    write_chain_gltf(&path, JOINTS);
    let opts = ModelOptions {
        smooth: true,
        ..ModelOptions::default()
    };
    let tmdl = bake_model(&path, &opts).unwrap();
    let mesh = Mesh::from_tmdl(&tmdl).unwrap();
    assert!(mesh.has_blend() && !mesh.has_wide_skin());
}

#[test]
fn the_budget_of_each_platform_is_its_caps() {
    for (p, joints, weights, key) in [
        (Platform::Pc, 128, 4, "pc"),
        (Platform::Web, 128, 4, "web"),
        (Platform::N64, 32, 2, "n64"),
        (Platform::N3ds, 32, 2, "n3ds"),
    ] {
        let b = SkinBudget::of(p);
        assert_eq!((b.max_joints, b.max_weights), (joints, weights), "{key}");
        assert_eq!(b.platform, key);
    }
}

fn project(dir: &Path, manifest_model: &str) -> std::path::PathBuf {
    let root = dir.join("assets");
    std::fs::create_dir_all(root.join("shared/models")).unwrap();
    std::fs::write(
        root.join("manifest.toml"),
        format!(
            "version = 1\n\n[models.column]\nfile = \"models/column.gltf\"\n{manifest_model}\n"
        ),
    )
    .unwrap();
    write_chain_gltf(&root.join("shared/models/column.gltf"), JOINTS);
    root
}

fn baked(out: &Path, logical: &str) -> Vec<u8> {
    let id = trino_core::asset_id(logical);
    std::fs::read(out.join(format!("{id:08x}.model"))).unwrap()
}

#[test]
fn the_manifest_bakes_the_wide_tier_for_the_pc_and_the_web() {
    for platform in [Platform::Pc, Platform::Web] {
        let dir = tempfile::tempdir().unwrap();
        let root = project(dir.path(), "skinning = \"smooth4\"");
        let out = dir.path().join("out");
        bake_all(&root, platform, &out).unwrap_or_else(|e| panic!("{platform:?}: {e}"));
        let blob = baked(&out, "models/column");
        let m = Mesh::from_tmdl(&blob).unwrap();
        assert_eq!(m.joint_count(), JOINTS, "{platform:?}");
        assert!(m.has_wide_skin(), "{platform:?}");
        assert!(m.find_clip(ClipId::from_name("slide")).is_some());
    }
}

#[test]
fn the_consoles_refuse_it_naming_the_model_the_limit_and_the_variant_key() {
    for (platform, key) in [(Platform::N64, "n64"), (Platform::N3ds, "n3ds")] {
        let dir = tempfile::tempdir().unwrap();
        let root = project(dir.path(), "skinning = \"smooth4\"");
        let err = bake_all(&root, platform, &dir.path().join("out"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("models/column"), "{platform:?}: {err}");
        assert!(err.contains("65 joints"), "{platform:?}: {err}");
        assert!(err.contains("32"), "{platform:?}: {err}");
        assert!(err.contains(key), "{platform:?}: {err}");
        assert!(err.contains("platforms"), "the way out is named: {err}");
    }
}

/// The way out the message names: bake the big model for the PC and the
/// Web only, and the consoles bake without it.
#[test]
fn restricting_the_model_to_the_pc_lets_a_console_bake_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(
        dir.path(),
        "skinning = \"smooth4\"\nplatforms = [\"pc\", \"web\"]",
    );
    for platform in [Platform::N64, Platform::N3ds] {
        let out = dir.path().join(format!("out-{platform:?}"));
        let report = bake_all(&root, platform, &out).unwrap();
        assert!(report.entries.is_empty(), "{platform:?}: nothing to bake");
    }
}

/// `smooth4` on a model a console can hold bakes the console's two
/// strongest weights, so one manifest entry serves every platform.
#[test]
fn smooth4_on_a_small_model_bakes_two_weights_on_a_console() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("assets");
    std::fs::create_dir_all(root.join("shared/models")).unwrap();
    std::fs::write(
        root.join("manifest.toml"),
        "version = 1\n\n[models.column]\nfile = \"models/column.gltf\"\nskinning = \"smooth4\"\n",
    )
    .unwrap();
    write_chain_gltf(&root.join("shared/models/column.gltf"), 12);
    for (platform, wide) in [
        (Platform::Pc, true),
        (Platform::Web, true),
        (Platform::N64, false),
        (Platform::N3ds, false),
    ] {
        let out = dir.path().join(format!("out-{platform:?}"));
        bake_all(&root, platform, &out).unwrap_or_else(|e| panic!("{platform:?}: {e}"));
        let blob = baked(&out, "models/column");
        let m = Mesh::from_tmdl(&blob).unwrap();
        assert_eq!(m.joint_count(), 12);
        assert_eq!(m.has_wide_skin(), wide, "{platform:?}");
        assert!(m.has_blend(), "{platform:?}: smooth either way");
    }
}

#[test]
fn an_unknown_skinning_value_is_a_bake_error() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path(), "skinning = \"smooth8\"");
    let err = bake_all(&root, Platform::Pc, &dir.path().join("out"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("smooth8") && err.contains("smooth4"), "{err}");
}

/// The synthetic rigs the cost benchmark and the demos share: the same
/// column at 32 and 65 joints encodes through the same path.
#[test]
fn the_synthetic_rig_encodes_at_both_tiers() {
    for (joints, binding) in [(32, Binding::Two), (65, Binding::Four)] {
        let mut data = chain(joints, 80, 8, 10.0, binding, 10);
        data.budget = Some(SkinBudget::WIDE);
        let tmdl = data.encode().unwrap();
        let mesh = Mesh::from_tmdl(&tmdl).unwrap();
        assert_eq!(mesh.joint_count(), joints);
        assert_eq!(mesh.has_wide_skin(), binding == Binding::Four);
        assert_eq!(mesh.has_blend(), binding != Binding::Rigid);
    }
    // A console budget refuses the 65-joint rig at encode time too.
    let mut data = chain(65, 80, 8, 10.0, Binding::Rigid, 4);
    data.budget = Some(SkinBudget::of(Platform::N64).for_model("models/rig"));
    let err = data.encode().unwrap_err();
    assert!(err.contains("models/rig") && err.contains("n64"), "{err}");
}
