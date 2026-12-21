//! The Unity export (issue #172, `docs/unity/EXPORT_FORMAT.md`).
//!
//! `tools/unity/fixture-export/` is what the exporter package writes for the
//! fixture project (`tools/unity/README.md` has the command). These tests
//! run the validator over it, through the library and through `cargo xtask
//! unity check-export`, read the fixture's facts out of it one by one (what
//! the importer of #173 will rely on), and damage copies of it: each damage
//! must fail in its group, by name.

use std::f64::consts::FRAC_1_SQRT_2;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use trino_unity::json::{self, Value};
use trino_unity::tuxb::{self, Elem};
use trino_unity::{Document, Export, Options, Report, Resolved, check, sha256};

const SCENE: &str = "Assets/Scenes/FixtureScene.unity";
const CASES_SCENE: &str = "Assets/Scenes/CasesScene.unity";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn fixture() -> PathBuf {
    root().join("tools/unity/fixture-export")
}

fn load() -> Export {
    Export::load(&fixture()).unwrap_or_else(|e| panic!("the fixture export does not load: {e}"))
}

fn doc<'a>(export: &'a Export, path: &str) -> &'a Document {
    export
        .document_at(path)
        .unwrap_or_else(|| panic!("no document for {path}"))
}

fn object<'a>(doc: &'a Document, path: &str) -> &'a Value {
    doc.object_at(path)
        .unwrap_or_else(|| panic!("no object at {path:?} in {}", doc.file))
}

fn component<'a>(object: &'a Value, kind: &str) -> &'a Value {
    object
        .arr("components")
        .iter()
        .find(|c| c.str("kind") == Some(kind))
        .unwrap_or_else(|| panic!("no {kind} on {:?}", object.str("path")))
}

/// The value of a dumped field (§6.5) by name.
fn field<'a>(fields: &'a [Value], name: &str) -> &'a Value {
    fields
        .iter()
        .find(|f| f.str("name") == Some(name))
        .unwrap_or_else(|| panic!("no field {name}"))
        .at("value")
}

fn entry<'a>(doc: &'a Document, section: &str, name: &str) -> &'a Value {
    doc.json
        .arr(section)
        .iter()
        .find(|e| e.str("name") == Some(name))
        .unwrap_or_else(|| panic!("no {name} in `{section}` of {}", doc.file))
}

fn nums(value: &Value) -> Vec<f64> {
    value
        .floats()
        .unwrap_or_else(|| panic!("not an array of numbers: {value:?}"))
}

#[track_caller]
fn close(got: &[f64], want: &[f64], tolerance: f64) {
    assert_eq!(got.len(), want.len(), "{got:?} vs {want:?}");
    for (g, w) in got.iter().zip(want) {
        assert!((g - w).abs() <= tolerance, "{got:?} is not {want:?}");
    }
}

/// The document and the object an asset reference names.
fn resolved_object<'a>(
    export: &'a Export,
    from: &'a Document,
    reference: &Value,
) -> (&'a Document, &'a Value) {
    match export.resolve(from, reference) {
        Some(Resolved::Object { doc, object }) => (doc, object),
        _ => panic!("{reference:?} does not name an object"),
    }
}

/// The document, the section and the entry an asset reference names.
fn resolved_entry<'a>(
    export: &'a Export,
    from: &'a Document,
    reference: &Value,
) -> (&'a Document, &'static str, &'a Value) {
    match export.resolve(from, reference) {
        Some(Resolved::Entry {
            doc,
            section,
            entry,
        }) => (doc, section, entry),
        _ => panic!("{reference:?} does not name a sub-asset"),
    }
}

// ---------------------------------------------------------------------------
// The validator on the fixture
// ---------------------------------------------------------------------------

#[test]
fn the_checked_in_export_passes_every_group() {
    let report = check(&fixture(), &Options::default());
    assert!(report.ok(), "{}", report.text());
    assert_eq!(
        report.passed,
        [
            "manifest",
            "text",
            "ids",
            "transforms",
            "references",
            "prefabs",
            "binaries",
            "meshes",
            "animation",
            "media"
        ]
    );
    // The three warnings are fixture content: a skeleton past Trino's 32
    // joints, a mirrored object and a stretched one.
    let mut codes: Vec<&str> = report.warnings.iter().map(|w| w.code).collect();
    codes.sort_unstable();
    assert_eq!(
        codes,
        ["large_skeleton", "negative_scale", "non_uniform_scale"]
    );

    let sum = report.summary.expect("a summary");
    assert_eq!(sum.exporter_version, "1.0.0");
    assert_eq!(sum.unity_version, "6000.3.24f1");
    assert_eq!(sum.scenes, 2);
    assert_eq!(sum.documents["prefabs"], 10);
    assert_eq!(sum.documents["models"], 3);
    assert_eq!(sum.documents["clips"], 7);
    assert_eq!(sum.documents["controllers"], 4);
    assert_eq!(sum.prefab_instances, 20);
    assert_eq!(sum.modifications, 198);
    assert_eq!(
        (sum.meshes, sum.skinned_meshes, sum.submeshes),
        (14, 4, 15),
        "meshes, skinned, submeshes"
    );
    assert_eq!((sum.vertices, sum.indices), (289, 786));
    assert_eq!(
        (sum.clips, sum.clip_samples, sum.sampled_frames),
        (9, 10, 154)
    );
    assert_eq!(sum.bins, 22);
    assert_eq!(sum.components_by_kind["missing_script"], 1);
    assert_eq!(sum.references["missing"], 4);
    assert_eq!(sum.diagnostics["warning"], 14);
    assert_eq!(sum.diagnostics["info"], 1);
}

fn xtask(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .current_dir(root())
        .env_remove("TRINO_PROJECT")
        .output()
        .expect("spawn xtask")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn the_command_reports_as_text_and_as_json() {
    let o = xtask(&["unity", "check-export", "tools/unity/fixture-export"]);
    let out = text(&o.stdout);
    assert!(o.status.success(), "{out}\n{}", text(&o.stderr));
    assert!(out.contains("checked: manifest, text, ids, transforms, references, prefabs, binaries, meshes, animation, media\n"), "{out}");
    assert!(out.ends_with("ok\n"), "{out}");
    assert!(
        out.contains("objects: 250 (20 prefab instances, 198 modifications)"),
        "{out}"
    );

    // --json is one JSON value and nothing else, in the format's own
    // canonical form.
    let o = xtask(&[
        "unity",
        "check-export",
        "tools/unity/fixture-export",
        "--json",
    ]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let out = text(&o.stdout);
    let r: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    assert_eq!(r["ok"], true);
    assert!(r["failed"].is_null());
    assert_eq!(r["passed"].as_array().unwrap().len(), 10);
    assert_eq!(r["errors"].as_array().unwrap().len(), 0);
    assert_eq!(r["warnings"].as_array().unwrap().len(), 3);
    assert_eq!(r["summary"]["objects"], 250);
    assert_eq!(
        r["summary"]["components_by_type"]["UnityEngine.BoxCollider"],
        9
    );
    assert_eq!(json::to_canonical(&json::parse(&out).unwrap()), out);

    // An export against itself is the determinism group passing.
    let o = xtask(&[
        "unity",
        "check-export",
        "tools/unity/fixture-export",
        "--against",
        "tools/unity/fixture-export",
        "--json",
    ]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let r: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(r["passed"].as_array().unwrap().len(), 11);
    assert_eq!(r["passed"][10], "determinism");
}

#[test]
fn the_command_refuses_what_it_does_not_know() {
    for args in [
        &["unity"][..],
        &["unity", "check-export"],
        &[
            "unity",
            "check-export",
            "tools/unity/fixture-export",
            "--nope",
        ],
        &["unity", "check-export", "tools/unity/no-such-folder"],
        &[
            "unity",
            "check-export",
            "tools/unity/fixture-export",
            "--against",
        ],
        &["unity", "import", "tools/unity/fixture-export"],
    ] {
        let o = xtask(args);
        assert!(!o.status.success(), "{args:?} passed");
        assert!(o.stdout.is_empty(), "{args:?} printed {}", text(&o.stdout));
        assert!(!o.stderr.is_empty(), "{args:?} said nothing");
    }
}

// ---------------------------------------------------------------------------
// The fixture's facts
// ---------------------------------------------------------------------------

#[test]
fn the_manifest_lists_the_scene_the_assets_and_what_stayed_outside() {
    let e = load();
    let m = &e.manifest;
    assert_eq!(m.str("format"), Some("trino-unity-export"));
    assert_eq!(m.at("format_version").as_u64(), Some(2));
    assert_eq!(m.str("build_target"), Some("StandaloneLinux64"));
    assert_eq!(m.str("product_name"), Some("TrinoUnityFixture"));
    assert_eq!(nums_or_strs(m.at("roots")), ["Assets"]);

    let scenes = m.arr("scenes");
    // The Build Settings list three scenes and the second one has no file
    // (`missing_scene`): the build index counts the ones that exist.
    assert_eq!(scenes.len(), 2);
    assert_eq!(scenes[0].str("path"), Some(SCENE));
    assert_eq!(scenes[0].at("build_index").as_i64(), Some(0));
    assert_eq!(scenes[1].str("path"), Some(CASES_SCENE));
    assert_eq!(scenes[1].at("build_index").as_i64(), Some(1));
    assert_eq!(m.arr("assets").len(), 50);
    assert_eq!(m.arr("bins").len(), 22);

    // Importers by their names: native assets and the scene are read from
    // the .meta (Unity reports all of them as the base `AssetImporter`).
    let scene = doc(&e, SCENE);
    assert_eq!(scene.json.str("importer"), Some("DefaultImporter"));
    for (path, importer) in [
        ("Assets/Prefabs/PrefabA.prefab", "PrefabImporter"),
        ("Assets/Models/AsymmetricF.fbx", "ModelImporter"),
        ("Assets/Textures/Brick.jpg", "TextureImporter"),
        ("Assets/Audio/Beep.ogg", "AudioImporter"),
        ("Assets/Materials/CustomMat.mat", "NativeFormatImporter"),
        ("Library/unity default resources", "builtin"),
    ] {
        assert_eq!(doc(&e, path).json.str("importer"), Some(importer), "{path}");
    }

    // Scripts and what lives in packages are external: named, not exported.
    let external = m.arr("external");
    assert_eq!(external.len(), 177);
    let script = external
        .iter()
        .find(|x| x.str("path") == Some("Assets/Scripts/FixtureBehaviour.cs"))
        .expect("the fixture's script is listed");
    assert_eq!(script.str("type"), Some("UnityEditor.MonoScript"));
    assert!(e.is_external(script.str("guid").unwrap(), "11500000"));

    // Every diagnostic is fixture content, and none is an error.
    let mut codes: Vec<(&str, &str)> = m
        .arr("diagnostics")
        .iter()
        .map(|d| (d.str("code").unwrap(), d.str("severity").unwrap()))
        .collect();
    codes.sort_unstable();
    let mut want = vec![
        ("missing_reference", "warning"),
        ("missing_reference", "warning"),
        ("missing_reference", "warning"),
        ("missing_reference", "warning"),
        ("missing_scene", "warning"),
        ("missing_script", "warning"),
        ("orphan_override", "warning"),
        ("orphan_override", "warning"),
        ("orphan_override", "warning"),
        ("orphan_override", "warning"),
        ("platform_override", "info"),
        ("rig_instance_differs", "warning"),
        ("rig_instance_differs", "warning"),
        ("rig_instance_differs", "warning"),
        ("unweighted_vertex", "warning"),
    ];
    want.sort_unstable();
    assert_eq!(codes, want);
}

fn nums_or_strs(value: &Value) -> Vec<&str> {
    value
        .as_arr()
        .unwrap_or(&[])
        .iter()
        .filter_map(Value::as_str)
        .collect()
}

#[test]
fn objects_are_depth_first_with_escaped_and_numbered_paths() {
    let e = load();
    let scene = doc(&e, SCENE);
    assert_eq!(scene.objects().len(), 90);
    let roots: Vec<&str> = scene
        .objects()
        .iter()
        .filter(|o| o.at("parent").is_null())
        .filter_map(|o| o.str("path"))
        .collect();
    assert_eq!(roots.len(), 38);
    assert_eq!(
        &roots[..4],
        ["Rot3Axes", "Gimbal90Y", "NegScale", "NonUniformParent"]
    );

    // Two siblings with one name: the second is numbered. A name with the
    // path's own characters is escaped in the path and intact in `name`.
    assert_eq!(object(scene, "Sibling").str("name"), Some("Sibling"));
    assert_eq!(object(scene, "Sibling#1").str("name"), Some("Sibling"));
    let weird = object(scene, "Weird\\/Name \\#1 café ");
    assert_eq!(weird.str("name"), Some("Weird/Name #1 café "));
    assert!(scene.object_at("mixamorig:Left.Arm 07.5").is_some());

    // Defaults are left out; what differs is written.
    let plain = object(scene, "Sibling");
    for key in ["active", "layer", "tag", "static_flags"] {
        assert!(plain.get(key).is_none(), "{key} written at its default");
    }
    assert_eq!(
        object(scene, "InactiveObj").at("active").as_bool(),
        Some(false)
    );
    assert_eq!(
        object(scene, "BuiltinCube").at("static_flags").as_u64(),
        Some(6)
    );
    assert_eq!(object(scene, "Main Camera").str("tag"), Some("MainCamera"));

    // A child's parent is the object before it.
    let child = object(scene, "NonUniformParent/NonUniformChild");
    assert_eq!(
        child.str("parent"),
        object(scene, "NonUniformParent").str("id")
    );
}

#[test]
fn a_rotated_box_collider_keeps_its_quaternion_and_its_world_matrix() {
    let e = load();
    let scene = doc(&e, SCENE);
    let o = object(scene, "RotatedBox");
    // 30° about Z, in Unity's x y z w order, with the shortest text that
    // reads back as the same float.
    let r = o.at("local").at("r");
    assert_eq!(
        json::to_canonical(r).trim_end(),
        "[0, 0, 0.258819073, 0.9659259]"
    );
    close(&nums(o.at("local").at("t")), &[2.0, 1.0, 0.0], 0.0);
    close(&nums(o.at("local").at("s")), &[1.0, 1.0, 1.0], 0.0);
    // Row-major 3×4, translation in the fourth column.
    let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
    close(
        &nums(o.at("world")),
        &[c, -s, 0.0, 2.0, s, c, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0],
        1e-6,
    );
    assert_eq!(o.at("layer").as_u64(), Some(8));
    assert_eq!(o.str("tag"), Some("FixtureTag"));
    assert_eq!(e.project.arr("layers")[8].as_str(), Some("Ground"));

    let collider = component(o, "box_collider");
    assert_eq!(collider.str("type"), Some("UnityEngine.BoxCollider"));
    let props = collider.at("props");
    close(&nums(props.at("center")), &[0.0, 0.1, 0.0], 1e-7);
    close(&nums(props.at("size")), &[4.0, 0.2, 2.0], 1e-7);
    assert_eq!(props.at("is_trigger").as_bool(), Some(false));
    assert!(props.at("material").is_null());
}

#[test]
fn rotations_on_three_axes_negative_and_non_uniform_scales() {
    let e = load();
    let scene = doc(&e, SCENE);
    let three = object(scene, "Rot3Axes");
    close(
        &nums(three.at("local").at("r")),
        &[0.158062354, 0.35760352, -0.193140522, 0.8999071],
        1e-9,
    );
    close(&nums(three.at("local").at("t")), &[1.0, 2.0, 3.0], 0.0);
    close(
        &nums(object(scene, "Gimbal90Y").at("local").at("r")),
        &[0.270598054, 0.6532815, -0.09229595, 0.7010574],
        1e-9,
    );
    close(
        &nums(object(scene, "NegScale").at("local").at("s")),
        &[-1.0, 1.0, 1.0],
        0.0,
    );
    close(
        &nums(object(scene, "NonUniformParent").at("local").at("s")),
        &[2.0, 0.5, 1.5],
        0.0,
    );
    // The mirrored object's world matrix carries the mirror.
    assert!(nums(object(scene, "NegScale").at("world"))[0] < 0.0);
}

#[test]
fn a_nested_prefab_instance_is_expanded_and_keeps_its_overrides() {
    let e = load();
    let scene = doc(&e, SCENE);
    let prefab_a = doc(&e, "Assets/Prefabs/PrefabA.prefab");
    let prefab_b = doc(&e, "Assets/Prefabs/PrefabB.prefab");
    let root = object(scene, "PrefabA_Renamed");
    let id = root.str("id").unwrap();
    let instance = root.at("instance");

    // The instance names its asset: PrefabA's root object.
    assert_eq!(instance.str("asset_kind"), Some("prefab"));
    let (asset_doc, asset_root) = resolved_object(&e, scene, instance.at("asset"));
    assert_eq!(asset_doc.path, prefab_a.path);
    assert_eq!(asset_root.str("path"), Some("PrefabA"));
    assert_eq!(prefab_a.json.str("main"), asset_root.str("id"));

    // Every member is in `objects` with its final values, marked with the
    // instance root and its own source in the asset.
    for (path, source) in [
        ("PrefabA_Renamed", "PrefabA"),
        ("PrefabA_Renamed/PrefabB", "PrefabA/PrefabB"),
        ("PrefabA_Renamed/PrefabB/Leaf", "PrefabA/PrefabB/Leaf"),
        ("PrefabA_Renamed/Extra", "PrefabA/Extra"),
    ] {
        let member = object(scene, path);
        assert_eq!(member.at("prefab").str("root"), Some(id), "{path}");
        assert_eq!(
            member.at("prefab").str("source"),
            object(prefab_a, source).str("id"),
            "{path}"
        );
    }

    // 15 overrides: the name, the root's placement (10), and four on the
    // leaf of the prefab nested inside PrefabA.
    let mods = instance.arr("modifications");
    assert_eq!(mods.len(), 15);
    let on_leaf: Vec<&Value> = mods
        .iter()
        .filter(|m| m.str("target_path") == Some("PrefabB/Leaf"))
        .collect();
    let moved: Vec<(&str, &str)> = on_leaf
        .iter()
        .filter(|m| m.at("target").str("type") == Some("UnityEngine.Transform"))
        .map(|m| (m.str("property").unwrap(), m.str("value").unwrap()))
        .collect();
    assert_eq!(
        moved,
        [
            ("m_LocalPosition.x", "0.5"),
            ("m_LocalPosition.y", "2.25"),
            ("m_LocalPosition.z", "-0.5")
        ]
    );
    let material = on_leaf
        .iter()
        .find(|m| m.str("property") == Some("m_Materials.Array.data[0]"))
        .expect("the material override");
    assert_eq!(
        material.at("target").str("type"),
        Some("UnityEngine.MeshRenderer")
    );
    let (material_doc, section, _) = resolved_entry(&e, scene, material.at("object"));
    assert_eq!(
        (material_doc.path.as_str(), section),
        ("Assets/Materials/CustomMat.mat", "materials")
    );
    let name = mods
        .iter()
        .find(|m| m.str("property") == Some("m_Name"))
        .expect("the name override");
    assert_eq!(
        (name.str("value"), name.str("target_path")),
        (Some("PrefabA_Renamed"), Some(""))
    );
    assert_eq!(
        mods.iter()
            .filter(|m| m.str("target_path") == Some(""))
            .count(),
        11
    );
    // A target is an object of the asset's document: the leaf, by its id there.
    let (target_doc, target) = resolved_object(&e, scene, moved_target(&on_leaf));
    assert_eq!(target_doc.path, prefab_a.path);
    assert_eq!(target.str("path"), Some("PrefabA/PrefabB/Leaf"));

    // The overrides are already applied to the expanded objects.
    let leaf = object(scene, "PrefabA_Renamed/PrefabB/Leaf");
    close(&nums(leaf.at("local").at("t")), &[0.5, 2.25, -0.5], 0.0);
    let world = nums(leaf.at("world"));
    close(&[world[3], world[7], world[11]], &[11.5, 2.25, -0.5], 1e-6);
    let renderer = component(leaf, "mesh_renderer");
    let (m, _, _) = resolved_entry(&e, scene, &renderer.at("props").arr("materials")[0]);
    assert_eq!(m.path, "Assets/Materials/CustomMat.mat");

    // One object and one component added, one component removed.
    let added = instance.arr("added_objects");
    assert_eq!(added.len(), 1);
    let added_child = object(scene, "PrefabA_Renamed/AddedChild");
    assert_eq!(added[0].as_str(), added_child.str("id"));
    assert!(added_child.get("prefab").is_none());
    let added_components = instance.arr("added_components");
    assert_eq!(added_components.len(), 1);
    let sphere = component(root, "sphere_collider");
    assert_eq!(added_components[0].as_str(), sphere.str("id"));
    assert!(sphere.get("source").is_none());
    let removed = instance.arr("removed_components");
    assert_eq!(removed.len(), 1);
    assert_eq!(
        removed[0].at("target").str("type"),
        Some("UnityEngine.BoxCollider")
    );
    assert_eq!(removed[0].str("target_path"), Some("PrefabB/Leaf"));
    assert!(instance.arr("removed_objects").is_empty());
    // The asset's leaf has the collider; the instance's leaf does not.
    let kinds = |o: &Value| -> Vec<String> {
        o.arr("components")
            .iter()
            .filter_map(|c| c.str("kind"))
            .map(str::to_string)
            .collect()
    };
    assert_eq!(
        kinds(object(prefab_b, "PrefabB/Leaf")),
        ["mesh_filter", "mesh_renderer", "box_collider"]
    );
    assert_eq!(kinds(leaf), ["mesh_filter", "mesh_renderer"]);

    // What is nested inside a prefab is described in that prefab's document:
    // PrefabA's own instance of PrefabB.
    let nested = object(prefab_a, "PrefabA/PrefabB");
    let nested_instance = nested.at("instance");
    assert_eq!(nested_instance.str("asset_kind"), Some("prefab"));
    assert_eq!(nested_instance.arr("modifications").len(), 11);
    let (nested_doc, nested_root) = resolved_object(&e, prefab_a, nested_instance.at("asset"));
    assert_eq!(nested_doc.path, prefab_b.path);
    assert_eq!(nested_root.str("path"), Some("PrefabB"));
    assert_eq!(
        object(prefab_a, "PrefabA/PrefabB/Leaf")
            .at("prefab")
            .str("root"),
        nested.str("id")
    );
}

/// The target of the first Transform override on the leaf.
fn moved_target<'a>(on_leaf: &[&'a Value]) -> &'a Value {
    on_leaf
        .iter()
        .find(|m| m.at("target").str("type") == Some("UnityEngine.Transform"))
        .expect("a transform override")
        .at("target")
}

#[test]
fn variants_and_model_instances_say_what_they_are() {
    let e = load();
    let scene = doc(&e, SCENE);
    let kind_and_mods = |path: &str| {
        let instance = object(scene, path).at("instance");
        (
            instance.str("asset_kind").unwrap().to_string(),
            instance.arr("modifications").len(),
        )
    };
    assert_eq!(kind_and_mods("PrefabAVariant"), ("variant".to_string(), 11));
    assert_eq!(kind_and_mods("ModelWrapper"), ("variant".to_string(), 11));
    assert_eq!(kind_and_mods("HeroInstance"), ("model".to_string(), 12));
    assert_eq!(kind_and_mods("AsymmetricF_Anim"), ("model".to_string(), 13));

    // A variant's document: its root is an instance of the base prefab, and
    // its own override (a material on the nested leaf) is in it.
    let variant = doc(&e, "Assets/Prefabs/PrefabAVariant.prefab");
    let root = object(variant, "PrefabAVariant");
    let instance = root.at("instance");
    assert_eq!(instance.str("asset_kind"), Some("prefab"));
    let (base, _) = resolved_object(&e, variant, instance.at("asset"));
    assert_eq!(base.path, "Assets/Prefabs/PrefabA.prefab");
    assert!(instance.arr("modifications").iter().any(|m| {
        m.str("property") == Some("m_Materials.Array.data[0]")
            && m.str("target_path") == Some("PrefabB/Leaf")
    }));

    // A prefab made from a model: an instance of the FBX's root.
    let wrapper = doc(&e, "Assets/Prefabs/ModelWrapper.prefab");
    let instance = object(wrapper, "ModelWrapper").at("instance");
    assert_eq!(instance.str("asset_kind"), Some("model"));
    let (model, _) = resolved_object(&e, wrapper, instance.at("asset"));
    assert_eq!(model.path, "Assets/Models/AsymmetricF.fbx");

    // A component added to a model instance in the scene.
    let anim = object(scene, "AsymmetricF_Anim");
    let animator = component(anim, "animator");
    assert_eq!(
        anim.at("instance").arr("added_components")[0].as_str(),
        animator.str("id")
    );
}

#[test]
fn a_mesh_with_two_submeshes_keeps_its_ranges_and_its_winding() {
    let e = load();
    let model = doc(&e, "Assets/Models/AsymmetricF.fbx");
    let mesh = entry(model, "meshes", "AsymmetricF");
    assert_eq!(mesh.str("origin"), Some("model"));
    assert_eq!(mesh.at("vertex_count").as_u64(), Some(11));
    assert_eq!(mesh.at("index_count").as_u64(), Some(18));
    // Not readable in the project, exported all the same.
    assert_eq!(mesh.at("readable").as_bool(), Some(false));
    let ranges: Vec<(u64, u64, &str)> = mesh
        .arr("submeshes")
        .iter()
        .map(|s| {
            (
                s.at("index_start").as_u64().unwrap(),
                s.at("index_count").as_u64().unwrap(),
                s.str("topology").unwrap(),
            )
        })
        .collect();
    assert_eq!(ranges, [(0, 6, "triangles"), (6, 12, "triangles")]);
    close(
        &nums(mesh.at("bounds").at("center")),
        &[-0.425, 0.0, 0.5],
        1e-6,
    );

    let bytes = e.read_bin(mesh.str("data").unwrap()).unwrap();
    let t = tuxb::parse(&bytes).unwrap();
    assert_eq!(t.kind, tuxb::KIND_MESH);
    let tags: Vec<&str> = t.streams.iter().map(|s| s.tag_str()).collect();
    assert_eq!(tags, ["POS ", "NRM ", "TAN ", "UV0 ", "IDX "]);
    let pos = t.stream(b"POS ").unwrap();
    assert_eq!((pos.elem, pos.components, pos.count), (Elem::F32, 3, 11));
    // The asymmetric F in Unity's own space (left-handed, as the Editor
    // holds it): the stem's first triangle, then the bar's.
    let p: Vec<f32> = pos.f32s().collect();
    assert_eq!(&p[..9], [-0.25, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
    let idx = t.stream(b"IDX ").unwrap();
    assert_eq!((idx.elem, idx.components, idx.count), (Elem::U32, 1, 18));
    assert_eq!(
        idx.u32s().collect::<Vec<_>>(),
        [0, 1, 2, 0, 2, 3, 4, 5, 3, 4, 3, 6, 7, 8, 9, 7, 9, 10]
    );

    // One material per submesh on the model's renderer, in order.
    let renderer = component(object(model, "AsymmetricF"), "mesh_renderer");
    let names: Vec<&str> = renderer
        .at("props")
        .arr("materials")
        .iter()
        .map(|m| resolved_entry(&e, model, m).2.str("name").unwrap())
        .collect();
    assert_eq!(names, ["F_StemMat", "F_BarMat"]);
    assert_eq!(
        model.json.at("model_import").str("animation_type"),
        Some("generic")
    );
}

#[test]
fn a_skinned_mesh_has_weights_bind_poses_and_bones() {
    let e = load();
    let model = doc(&e, "Assets/Models/HumanoidHero.fbx");
    let mesh = entry(model, "meshes", "HeroBody");
    assert_eq!(mesh.at("vertex_count").as_u64(), Some(150));
    assert_eq!(mesh.at("index_count").as_u64(), Some(576));
    assert_eq!(mesh.at("bones_per_vertex").as_u64(), Some(4));
    assert_eq!(mesh.at("bind_pose_count").as_u64(), Some(37));

    let bytes = e.read_bin(mesh.str("data").unwrap()).unwrap();
    let t = tuxb::parse(&bytes).unwrap();
    let tags: Vec<&str> = t.streams.iter().map(|s| s.tag_str()).collect();
    assert_eq!(
        tags,
        ["POS ", "NRM ", "TAN ", "IDX ", "BIX ", "BWT ", "BIND"]
    );
    let bix = t.stream(b"BIX ").unwrap();
    assert_eq!((bix.elem, bix.components, bix.count), (Elem::U16, 4, 150));
    let bwt = t.stream(b"BWT ").unwrap();
    assert_eq!((bwt.elem, bwt.components, bwt.count), (Elem::F32, 4, 150));
    let bind = t.stream(b"BIND").unwrap();
    assert_eq!(
        (bind.elem, bind.components, bind.count),
        (Elem::F32, 12, 37)
    );
    // Four influences per vertex, heaviest first, adding up to 1.
    let w: Vec<f32> = bwt.f32s().collect();
    for v in w.chunks(4) {
        assert!((v.iter().sum::<f32>() - 1.0).abs() < 1e-4, "{v:?}");
        assert!(v.windows(2).all(|p| p[0] >= p[1]), "{v:?}");
    }
    assert_eq!(bix.u16s().take(4).collect::<Vec<_>>(), [7, 8, 5, 4]);
    assert_eq!(bix.u16s().max(), Some(36));

    // The renderer's bones: one object of the model per bind pose.
    let renderer = component(
        object(model, "HumanoidHero/HeroBody"),
        "skinned_mesh_renderer",
    );
    let bones = renderer.at("props").arr("bones");
    assert_eq!(bones.len(), 37);
    let (_, first) = resolved_object(&e, model, &bones[0]);
    assert_eq!(first.str("name"), Some("Hips"));
    let (_, section, target) = resolved_entry(&e, model, renderer.at("props").at("mesh"));
    assert_eq!((section, target.str("name")), ("meshes", Some("HeroBody")));

    // The Humanoid avatar: 23 mapped bones over the 41 objects of the rig.
    let avatar = entry(model, "avatars", "HumanoidHeroAvatar");
    assert_eq!(avatar.at("is_human").as_bool(), Some(true));
    assert_eq!(avatar.at("is_valid").as_bool(), Some(true));
    assert_eq!(avatar.arr("human").len(), 23);
    assert_eq!(avatar.arr("skeleton").len(), 41);
    assert_eq!(avatar.arr("human")[0].str("human"), Some("Hips"));
    assert_eq!(
        model.json.at("model_import").str("animation_type"),
        Some("human")
    );
}

/// Element `joint` of frame `frame` of a clip's `TRS ` stream: t, r, s.
fn sampled(trs: &tuxb::Stream, joints: usize, frame: usize, joint: usize) -> Vec<f64> {
    let at = (frame * joints + joint) * 10;
    (at..at + 10).map(|i| trs.f32(i) as f64).collect()
}

#[test]
fn a_humanoid_clip_is_sampled_on_its_rig() {
    let e = load();
    let clips = doc(&e, "Assets/Animations/HeroWalk.anim");
    let hero = doc(&e, "Assets/Models/HumanoidHero.fbx");
    let clip = entry(clips, "clips", "HeroWalk");
    assert_eq!(clip.at("human_motion").as_bool(), Some(true));
    assert_eq!(clip.at("length").as_f64(), Some(0.5));
    assert_eq!(clip.at("frame_rate").as_f64(), Some(30.0));
    assert_eq!(clip.at("loop").as_bool(), Some(true));
    // Muscle curves mean nothing outside Unity: counted, not written.
    assert_eq!(clip.at("skipped_curves").as_u64(), Some(130));
    assert!(clip.arr("curves").is_empty());

    let events = clip.arr("events");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].str("function"), Some("OnFootstep"));
    assert_eq!(events[0].at("time").as_f64(), Some(0.25));
    assert_eq!(events[0].at("float").as_f64(), Some(1.0));
    assert_eq!(events[0].at("int").as_i64(), Some(2));
    assert_eq!(events[0].str("string"), Some("left_foot"));

    // One sample, on the FBX's rig: floor(0.5 × 30 + 0.5) + 1 = 16 frames
    // of its 41 objects, the root first.
    let samples = clip.arr("samples");
    assert_eq!(samples.len(), 1);
    let sample = &samples[0];
    assert_eq!(sample.at("frame_count").as_u64(), Some(16));
    let (rig_doc, rig) = resolved_object(&e, clips, sample.at("rig"));
    assert_eq!(rig_doc.path, hero.path);
    assert_eq!(rig.str("path"), Some("HumanoidHero"));
    let joints: Vec<&str> = sample
        .arr("joints")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(joints.len(), 41);
    assert_eq!(joints, hero.subtree(rig.str("id").unwrap()));
    let names: Vec<&str> = joints
        .iter()
        .map(|id| hero.object(id).unwrap().str("name").unwrap())
        .collect();
    assert_eq!(
        &names[..4],
        ["HumanoidHero", "HeroArmature", "Hips", "LeftUpperLeg"]
    );
    assert!(sample.arr("missing_paths").is_empty());

    let bytes = e.read_bin(sample.str("data").unwrap()).unwrap();
    let t = tuxb::parse(&bytes).unwrap();
    assert_eq!(t.kind, tuxb::KIND_CLIP);
    let trs = t.stream(b"TRS ").unwrap();
    assert_eq!(
        (trs.elem, trs.components, trs.count),
        (Elem::F32, 10, 16 * 41)
    );

    // The root walks forward (+Z) with the clip's root motion: start,
    // middle and end.
    let at = |frame, joint| sampled(trs, 41, frame, joint);
    close(&at(0, 0)[..3], &[0.00247, 0.0, 0.00046], 1e-4);
    close(&at(7, 0)[..3], &[0.00246, 0.02818, 0.4504], 1e-4);
    close(&at(15, 0)[..3], &[0.00247, 0.0, 0.90046], 1e-4);
    close(&at(7, 0)[3..7], &[0.0, -0.03672, 0.0, 0.99933], 1e-4);
    // The left thigh swings back, forward and back again (x y z w), in
    // place under the hips, at unit scale.
    let thigh = 3;
    close(&at(0, thigh)[3..7], &[0.98473, 0.0, 0.0, -0.17411], 1e-4);
    close(&at(7, thigh)[3..7], &[0.98473, 0.0, 0.0, 0.17411], 1e-4);
    close(&at(15, thigh)[3..7], &[0.98473, 0.0, 0.0, -0.17411], 1e-4);
    for frame in [0, 7, 15] {
        close(&at(frame, thigh)[..3], &[-0.1, -0.03, 0.0], 1e-4);
        close(&at(frame, thigh)[7..], &[1.0, 1.0, 1.0], 1e-5);
    }
    // The hips stay at their height.
    close(
        &[at(0, 2)[2], at(7, 2)[2], at(15, 2)[2]],
        &[0.95, 0.9513, 0.95],
        1e-4,
    );
}

#[test]
fn a_generic_clip_and_a_property_curve() {
    let e = load();
    let scene = doc(&e, SCENE);

    // The FBX's own clip, sampled on the instance in the scene (the only
    // Animator that plays it): the rig is a scene object.
    let model = doc(&e, "Assets/Models/AsymmetricF.fbx");
    let spin = entry(model, "clips", "AsymmetricF|SpinF");
    let sample = &spin.arr("samples")[0];
    assert_eq!(sample.at("frame_count").as_u64(), Some(16));
    assert_eq!(sample.at("rig").str("guid"), Some(scene.guid.as_str()));
    let rig = scene
        .object(sample.at("rig").str("file_id").unwrap())
        .expect("the rig");
    assert_eq!(rig.str("path"), Some("AsymmetricF_Anim"));
    assert_eq!(sample.arr("joints").len(), 1);
    let bytes = e.read_bin(sample.str("data").unwrap()).unwrap();
    let t = tuxb::parse(&bytes).unwrap();
    let trs = t.stream(b"TRS ").unwrap();
    assert_eq!(trs.count, 16);
    close(
        &sampled(trs, 1, 0, 0)[3..7],
        &[-FRAC_1_SQRT_2, 0.0, 0.0, FRAC_1_SQRT_2],
        1e-4,
    );
    close(
        &sampled(trs, 1, 7, 0)[3..7],
        &[-0.66345, -0.24462, -0.24462, 0.66345],
        1e-4,
    );
    close(
        &sampled(trs, 1, 15, 0)[3..7],
        &[-0.5, -0.5, -0.5, 0.5],
        1e-4,
    );

    // A curve that is not a transform stays a curve, with its keys.
    let clips = doc(&e, "Assets/Animations/MatPulse.anim");
    let pulse = entry(clips, "clips", "MatPulse");
    let curves = pulse.arr("curves");
    assert_eq!(curves.len(), 1);
    assert_eq!(curves[0].str("path"), Some("HeroBody"));
    assert_eq!(
        curves[0].str("component_type"),
        Some("UnityEngine.SkinnedMeshRenderer")
    );
    assert_eq!(curves[0].str("property"), Some("material._BaseColor.r"));
    let keys = curves[0].at("curve").arr("keys");
    assert_eq!(keys.len(), 2);
    close(&nums(&keys[0])[..2], &[0.0, 0.2], 1e-7);
    close(&nums(&keys[1])[..2], &[0.5, 1.0], 1e-7);
}

#[test]
fn a_script_keeps_every_field_its_curve_and_its_references() {
    let e = load();
    let scene = doc(&e, SCENE);
    let host = object(scene, "ScriptHost");
    let script = component(host, "script");
    assert_eq!(script.str("type"), Some("Trino.Fixture.FixtureBehaviour"));
    let description = script.at("script");
    assert_eq!(
        description.str("class"),
        Some("Trino.Fixture.FixtureBehaviour")
    );
    assert_eq!(description.str("assembly"), Some("Assembly-CSharp"));
    assert_eq!(
        description.str("path"),
        Some("Assets/Scripts/FixtureBehaviour.cs")
    );
    let fields = script.arr("fields");

    // Plain values, in declaration order.
    assert_eq!(fields[0].str("name"), Some("intVal"));
    assert_eq!(field(fields, "intVal").as_i64(), Some(42));
    assert_eq!(field(fields, "longVal").as_i64(), Some(9_000_000_000_123));
    assert_eq!(field(fields, "floatVal").as_f64(), Some(3.5));
    assert_eq!(field(fields, "doubleVal").as_f64(), Some(1.23456789012345));
    assert_eq!(
        field(fields, "stringVal").as_str(),
        Some("hello \"trino\"\nline2")
    );
    let mode = field(fields, "mode");
    assert_eq!(
        (mode.str("name"), mode.at("value").as_i64()),
        (Some("Patrol"), Some(1))
    );
    // A flags value with no single name keeps its number.
    let flags = field(fields, "flags");
    assert!(flags.at("name").is_null());
    assert_eq!(flags.at("value").as_i64(), Some(5));
    assert_eq!(field(fields, "layerMask").as_u64(), Some(768));
    close(
        &nums(field(fields, "colorVal")),
        &[0.25, 0.5, 0.75, 1.0],
        1e-7,
    );

    // The curve: time, value, in and out tangents, in and out weights and
    // the weighted mode per key; an infinite tangent is a string.
    let curve = field(fields, "easeCurve");
    let keys = curve.arr("keys");
    assert_eq!(keys.len(), 3);
    assert_eq!(
        json::to_canonical(curve.at("keys")).trim_end(),
        "[\n  [0, 0, 0, \"Infinity\", 0, 0, 0],\n  [0.5, 1, 0, 0, 0.25, 0.75, 3],\n  [1, 0.5, -1, 0, 0, 0, 0]\n]"
    );
    assert_eq!(keys[0].as_arr().unwrap()[3].as_f64(), Some(f64::INFINITY));
    assert_eq!(curve.at("pre_wrap").as_i64(), Some(8));
    assert_eq!(curve.at("post_wrap").as_i64(), Some(2));
    let gradient = field(fields, "colorGradient");
    assert_eq!(gradient.arr("color_keys").len(), 2);
    assert_eq!(gradient.arr("alpha_keys").len(), 2);

    // An array of structs, an array of floats and an empty array.
    let sections = field(fields, "sections").as_arr().unwrap();
    assert_eq!(sections.len(), 2);
    let second = sections[1].as_arr().unwrap();
    assert_eq!(field(second, "length").as_f64(), Some(15.707963));
    assert_eq!(field(second, "turnDegrees").as_f64(), Some(90.0));
    close(&nums(field(fields, "weights")), &[0.25, 0.5, 1.0], 0.0);
    assert!(field(fields, "emptyInts").as_arr().unwrap().is_empty());

    // References: another object of the scene, its Transform (named by the
    // GameObject), one of its components, an object inside a prefab
    // instance, assets, and one that is gone.
    let rotated = object(scene, "RotatedBox");
    let other = field(fields, "otherObject");
    assert_eq!(other.str("type"), Some("UnityEngine.GameObject"));
    assert_eq!(
        resolved_object(&e, scene, other).1.str("path"),
        Some("RotatedBox")
    );
    let transform = field(fields, "otherTransform");
    assert_eq!(transform.str("type"), Some("UnityEngine.Transform"));
    assert_eq!(transform.str("object"), rotated.str("id"));
    match e.resolve(scene, field(fields, "otherCollider")) {
        Some(Resolved::Component {
            object, component, ..
        }) => {
            assert_eq!(object.str("path"), Some("RotatedBox"));
            assert_eq!(component.str("kind"), Some("box_collider"));
        }
        _ => panic!("otherCollider does not name a component"),
    }
    let (_, inside) = resolved_object(&e, scene, field(fields, "prefabInstanceChild"));
    assert_eq!(inside.str("path"), Some("PrefabA_Renamed/PrefabB/Leaf"));
    let (prefab, prefab_root) = resolved_object(&e, scene, field(fields, "prefabAsset"));
    assert_eq!(prefab.path, "Assets/Prefabs/PrefabA.prefab");
    assert_eq!(prefab_root.str("path"), Some("PrefabA"));
    let (material, _, _) = resolved_entry(&e, scene, field(fields, "materialAsset"));
    assert_eq!(material.path, "Assets/Materials/UrpLitGlass.mat");
    let (_, section, sprite) = resolved_entry(&e, scene, field(fields, "spriteAsset"));
    assert_eq!((section, sprite.str("name")), ("sprites", Some("TileBlue")));
    let (config, section, _) = resolved_entry(&e, scene, field(fields, "configAsset"));
    assert_eq!(
        (config.path.as_str(), section),
        ("Assets/Data/ConfigA.asset", "scriptable_objects")
    );
    assert!(matches!(
        e.resolve(scene, field(fields, "missingRef")),
        Some(Resolved::Missing)
    ));

    // A [SerializeReference] value with its concrete type.
    let payload = field(fields, "payload");
    assert_eq!(
        payload.str("managed_type"),
        Some("Assembly-CSharp Trino.Fixture.BouncePayload")
    );
    assert_eq!(field(payload.arr("fields"), "height").as_f64(), Some(4.5));
    assert_eq!(
        field(payload.arr("fields"), "tag").as_str(),
        Some("super_spring")
    );
}

#[test]
fn a_persistent_unity_event_call_names_its_target_and_method() {
    let e = load();
    let scene = doc(&e, SCENE);
    let host = object(scene, "ScriptHost");
    let script = component(host, "script");
    let event = field(script.arr("fields"), "onTriggerEvent")
        .as_arr()
        .unwrap();
    let group = field(event, "m_PersistentCalls").as_arr().unwrap();
    let calls = field(group, "m_Calls").as_arr().unwrap();
    assert_eq!(calls.len(), 1);
    let call = calls[0].as_arr().unwrap();
    assert_eq!(
        field(call, "m_MethodName").as_str(),
        Some("OnFixtureSignal")
    );
    let state = field(call, "m_CallState");
    assert_eq!(
        (state.str("name"), state.at("value").as_i64()),
        (Some("RuntimeOnly"), Some(2))
    );
    // The target is the script component itself, on this object.
    match e.resolve(scene, field(call, "m_Target")) {
        Some(Resolved::Component {
            object, component, ..
        }) => {
            assert_eq!(object.str("path"), Some("ScriptHost"));
            assert_eq!(component.str("id"), script.str("id"));
            assert_eq!(
                component.str("type"),
                Some("Trino.Fixture.FixtureBehaviour")
            );
        }
        _ => panic!("m_Target does not name a component"),
    }
}

#[test]
fn built_in_scene_embedded_and_shared_meshes() {
    let e = load();
    let scene = doc(&e, SCENE);

    // Unity's cube: a document for the built-in container, with the data.
    let cube_ref = component(object(scene, "BuiltinCube"), "mesh_filter")
        .at("props")
        .at("mesh");
    let (builtin, section, cube) = resolved_entry(&e, scene, cube_ref);
    assert_eq!(builtin.path, "Library/unity default resources");
    assert_eq!(builtin.json.str("main"), Some("0"));
    assert_eq!(
        (section, cube.str("name"), cube.str("origin")),
        ("meshes", Some("Cube"), Some("builtin"))
    );
    assert_eq!(cube.str("file_id"), Some("10202"));
    assert_eq!(cube.at("vertex_count").as_u64(), Some(24));
    assert_eq!(cube.at("index_count").as_u64(), Some(36));
    let bytes = e.read_bin(cube.str("data").unwrap()).unwrap();
    assert_eq!(
        tuxb::parse(&bytes).unwrap().stream(b"POS ").unwrap().count,
        24
    );

    // A mesh and a material that live in the scene file: sections of the
    // scene's document, numbered from 1, referenced by the scene's guid.
    let scene_mesh = component(object(scene, "SceneMeshObj"), "mesh_filter")
        .at("props")
        .at("mesh");
    assert_eq!(scene_mesh.str("guid"), Some(scene.guid.as_str()));
    let (owner, section, quad) = resolved_entry(&e, scene, scene_mesh);
    assert_eq!((owner.path.as_str(), section), (SCENE, "meshes"));
    assert_eq!(
        (quad.str("name"), quad.str("origin"), quad.str("file_id")),
        (Some("SceneQuad"), Some("scene"), Some("1"))
    );
    let scene_material = &component(object(scene, "SceneMeshObj"), "mesh_renderer")
        .at("props")
        .arr("materials")[0];
    let (_, section, material) = resolved_entry(&e, scene, scene_material);
    assert_eq!(
        (section, material.str("name"), material.str("file_id")),
        ("materials", Some("SceneMat"), Some("2"))
    );

    // Two procedural meshes of one `.asset` with the same vertices share
    // one binary; each keeps its own entry.
    let procedural = doc(&e, "Assets/Meshes/Procedural_Meshes.asset");
    let meshes = procedural.json.arr("meshes");
    assert_eq!(meshes.len(), 2);
    assert_eq!(meshes[0].str("data"), meshes[1].str("data"));
    assert_ne!(meshes[0].str("file_id"), meshes[1].str("file_id"));
    assert_eq!(meshes[0].str("origin"), Some("asset"));
    let bytes = e.read_bin(meshes[0].str("data").unwrap()).unwrap();
    let t = tuxb::parse(&bytes).unwrap();
    let tags: Vec<&str> = t.streams.iter().map(|s| s.tag_str()).collect();
    assert_eq!(tags, ["POS ", "NRM ", "COL ", "UV0 ", "UV1 ", "IDX "]);
    let colors = t.stream(b"COL ").unwrap();
    assert_eq!((colors.elem, colors.components), (Elem::U8, 4));
    assert_eq!(
        procedural.json.arr("materials")[0].str("name"),
        Some("ProcEmbeddedMat")
    );
}

#[test]
fn colliders_bodies_lights_and_the_camera_are_typed() {
    let e = load();
    let scene = doc(&e, SCENE);
    let props = |path: &str, kind: &str| component(object(scene, path), kind).at("props");

    let sphere = props("SphereObj", "sphere_collider");
    assert_eq!(sphere.at("radius").as_f64(), Some(0.6));
    // A physics material is a native asset: dumped in `native`, by type.
    let bouncy = doc(&e, "Assets/Data/Bouncy.physicMaterial");
    assert_eq!(
        sphere.at("material").str("guid"),
        Some(bouncy.guid.as_str())
    );
    let native = &bouncy.json.arr("native")[0];
    assert_eq!(native.str("type"), Some("UnityEngine.PhysicsMaterial"));
    assert_eq!(native.str("file_id"), sphere.at("material").str("file_id"));

    let capsule = props("CapsuleXObj", "capsule_collider");
    assert_eq!(capsule.at("direction").as_u64(), Some(0));
    assert_eq!(capsule.at("height").as_f64(), Some(2.0));
    assert_eq!(capsule.at("radius").as_f64(), Some(0.4));

    let convex = props("ConvexMeshColObj", "mesh_collider");
    assert_eq!(convex.at("convex").as_bool(), Some(true));
    assert_eq!(
        resolved_entry(&e, scene, convex.at("mesh")).2.str("name"),
        Some("Cube")
    );
    let concave = props("ConcaveMeshColObj", "mesh_collider");
    assert_eq!(concave.at("convex").as_bool(), Some(false));
    assert_eq!(
        resolved_entry(&e, scene, concave.at("mesh")).0.path,
        "Assets/Meshes/Procedural_Meshes.asset"
    );
    assert_eq!(
        props("TriggerBox", "box_collider")
            .at("is_trigger")
            .as_bool(),
        Some(true)
    );
    assert_eq!(
        props("RigidBodyObj", "rigidbody").at("mass").as_f64(),
        Some(2.5)
    );
    let character = props("CharCtrlObj", "character_controller");
    assert_eq!(character.at("height").as_f64(), Some(1.8));
    assert_eq!(character.at("radius").as_f64(), Some(0.35));
    assert_eq!(character.at("slope_limit").as_f64(), Some(45.0));
    assert_eq!(character.at("step_offset").as_f64(), Some(0.3));

    let sun = props("SunLight", "light");
    assert_eq!(sun.str("type"), Some("directional"));
    assert_eq!(sun.at("intensity").as_f64(), Some(1.2));
    assert_eq!(sun.str("shadows"), Some("soft"));
    close(&nums(sun.at("color")), &[1.0, 0.95, 0.85, 1.0], 1e-7);
    let point = props("PointLight", "light");
    assert_eq!(
        (point.str("type"), point.at("range").as_f64()),
        (Some("point"), Some(8.0))
    );
    let spot = props("SpotLight", "light");
    assert_eq!(
        (spot.str("type"), spot.at("spot_angle").as_f64()),
        (Some("spot"), Some(45.0))
    );

    let camera = props("Main Camera", "camera");
    assert_eq!(camera.at("field_of_view").as_f64(), Some(60.0));
    assert_eq!(camera.str("clear_flags"), Some("skybox"));
    assert_eq!(camera.at("near").as_f64(), Some(0.3));
    assert_eq!(camera.at("far").as_f64(), Some(500.0));

    // A missing script is a component without an id, and a diagnostic.
    let missing = component(object(scene, "MissingScriptObj"), "missing_script");
    assert!(missing.at("id").is_null());

    // What has no typed form is `other` or `script`: the dump as it is.
    let kinds: Vec<&str> = object(scene, "ParticleObj")
        .arr("components")
        .iter()
        .filter_map(|c| c.str("kind"))
        .collect();
    assert_eq!(kinds, ["other", "other"]);
    let volume = component(object(scene, "GlobalVolume"), "script");
    assert_eq!(volume.str("type"), Some("UnityEngine.Rendering.Volume"));
    let (profile, _, _) = resolved_entry(&e, scene, field(volume.arr("fields"), "sharedProfile"));
    assert_eq!(profile.path, "Assets/Data/GlobalVolumeProfile.asset");
}

#[test]
fn materials_textures_sprites_and_audio() {
    let e = load();

    let glass = entry(
        doc(&e, "Assets/Materials/UrpLitGlass.mat"),
        "materials",
        "UrpLitGlass",
    );
    assert_eq!(
        glass.at("shader").str("name"),
        Some("Universal Render Pipeline/Lit")
    );
    assert_eq!(glass.at("urp").str("surface"), Some("transparent"));
    assert_eq!(glass.at("urp").at("double_sided").as_bool(), Some(true));
    let base_map = glass
        .arr("properties")
        .iter()
        .find(|p| p.str("name") == Some("_BaseMap"))
        .expect("_BaseMap");
    close(&nums(base_map.at("scale")), &[2.0, 3.0], 1e-7);
    close(&nums(base_map.at("offset")), &[0.1, 0.2], 1e-7);
    let (texture, section, _) = resolved_entry(
        &e,
        doc(&e, "Assets/Materials/UrpLitGlass.mat"),
        base_map.at("texture"),
    );
    assert_eq!(
        (texture.path.as_str(), section),
        ("Assets/Textures/Brick.jpg", "textures")
    );

    let flat = entry(
        doc(&e, "Assets/Materials/UrpUnlitFlat.mat"),
        "materials",
        "UrpUnlitFlat",
    );
    assert_eq!(flat.at("urp").str("surface"), Some("opaque"));
    // A shader that is not URP's has no `urp` block: its properties only.
    let custom = entry(
        doc(&e, "Assets/Materials/CustomMat.mat"),
        "materials",
        "CustomMat",
    );
    assert_eq!(
        custom.at("shader").str("name"),
        Some("TrinoFixture/SimpleCustom")
    );
    assert!(custom.get("urp").is_none());

    // A JPEG is copied as it is; its import settings carry the override.
    let brick_doc = doc(&e, "Assets/Textures/Brick.jpg");
    let brick = entry(brick_doc, "textures", "Brick");
    assert_eq!(
        (brick.at("width").as_u64(), brick.at("height").as_u64()),
        (Some(16), Some(16))
    );
    assert_eq!(brick.str("image_origin"), Some("source"));
    let image = e.dir.join(brick.str("image").unwrap());
    assert_eq!(&std::fs::read(image).unwrap()[..3], [0xff, 0xd8, 0xff]);
    let standalone = brick_doc
        .json
        .at("texture_import")
        .arr("platforms")
        .iter()
        .find(|p| p.str("target") == Some("Standalone"))
        .expect("the Standalone settings");
    assert_eq!(standalone.at("overridden").as_bool(), Some(true));
    assert_eq!(standalone.at("max_size").as_u64(), Some(64));

    // A sprite sheet: rects in pixels from the bottom left, border, pivot.
    let sheet = doc(&e, "Assets/Textures/SpriteSheet.png");
    let texture = entry(sheet, "textures", "SpriteSheet");
    assert_eq!(
        (
            texture.at("source_width").as_u64(),
            texture.at("source_height").as_u64()
        ),
        (Some(32), Some(16))
    );
    assert_eq!(sheet.json.arr("sprites").len(), 2);
    let blue = entry(sheet, "sprites", "TileBlue");
    close(&nums(blue.at("rect")), &[16.0, 0.0, 16.0, 16.0], 0.0);
    close(&nums(blue.at("border")), &[1.0, 1.0, 1.0, 1.0], 0.0);
    close(&nums(blue.at("pivot")), &[0.25, 0.75], 1e-7);
    let red = entry(sheet, "sprites", "TileRed");
    close(&nums(red.at("rect")), &[0.0, 0.0, 16.0, 16.0], 0.0);
    close(&nums(red.at("border")), &[2.0, 2.0, 2.0, 2.0], 0.0);
    assert_eq!(
        sheet.json.at("texture_import").str("sprite_mode"),
        Some("multiple")
    );

    let beep_doc = doc(&e, "Assets/Audio/Beep.ogg");
    let beep = entry(beep_doc, "audio", "Beep");
    assert_eq!(beep.at("channels").as_u64(), Some(1));
    assert_eq!(beep.at("frequency").as_u64(), Some(22050));
    assert_eq!(beep.at("samples").as_u64(), Some(4410));
    assert_eq!(
        &std::fs::read(e.dir.join(beep.str("file").unwrap())).unwrap()[..4],
        b"OggS"
    );
}

#[test]
fn a_controller_keeps_layers_states_transitions_and_blend_trees() {
    let e = load();
    let controller_doc = doc(&e, "Assets/Animations/HeroController.controller");
    let controller = entry(controller_doc, "controllers", "HeroController");
    let parameters: Vec<(&str, &str)> = controller
        .arr("parameters")
        .iter()
        .map(|p| (p.str("name").unwrap(), p.str("type").unwrap()))
        .collect();
    assert_eq!(parameters, [("Speed", "float"), ("Jump", "trigger")]);

    let layers = controller.arr("layers");
    assert_eq!(layers.len(), 2);
    assert_eq!(layers[1].str("name"), Some("UpperBody"));
    assert_eq!(layers[1].str("blending"), Some("additive"));
    assert_eq!(layers[1].at("default_weight").as_f64(), Some(0.5));

    let machine = layers[0].at("machine");
    assert_eq!(machine.str("default_state"), Some("Locomotion"));
    let states = machine.arr("states");
    assert_eq!(states.len(), 2);
    let tree = states[0].at("motion").at("blend_tree");
    assert_eq!(tree.str("type"), Some("simple_1d"));
    assert_eq!(tree.str("parameter"), Some("Speed"));
    assert_eq!(tree.arr("children").len(), 2);
    let child_clip = tree.arr("children")[0].at("motion").at("clip");
    assert_eq!(
        resolved_entry(&e, controller_doc, child_clip).2.str("name"),
        Some("HeroWalk")
    );
    let action_clip = states[1].at("motion").at("clip");
    assert_eq!(
        resolved_entry(&e, controller_doc, action_clip)
            .2
            .str("name"),
        Some("MatPulse")
    );

    let transition = &states[0].arr("transitions")[0];
    assert_eq!(transition.str("to_state"), Some("Action"));
    assert_eq!(transition.at("has_exit_time").as_bool(), Some(true));
    assert_eq!(transition.at("exit_time").as_f64(), Some(0.8));
    let condition = &transition.arr("conditions")[0];
    assert_eq!(
        (condition.str("parameter"), condition.str("mode")),
        (Some("Speed"), Some("greater"))
    );
    assert_eq!(condition.at("threshold").as_f64(), Some(0.5));
    let any = &machine.arr("any_state_transitions")[0];
    assert_eq!(any.str("to_state"), Some("Action"));
    assert_eq!(any.arr("conditions")[0].str("parameter"), Some("Jump"));

    // The Animator in the scene names the controller and the avatar.
    let scene = doc(&e, SCENE);
    let animator = component(object(scene, "HeroInstance"), "animator").at("props");
    let (c, _, _) = resolved_entry(&e, scene, animator.at("controller"));
    assert_eq!(c.path, controller_doc.path);
    let (a, section, _) = resolved_entry(&e, scene, animator.at("avatar"));
    assert_eq!(
        (a.path.as_str(), section),
        ("Assets/Models/HumanoidHero.fbx", "avatars")
    );
}

#[test]
fn scriptable_objects_and_the_project_settings() {
    let e = load();
    let config_doc = doc(&e, "Assets/Data/ConfigA.asset");
    let config = entry(config_doc, "scriptable_objects", "ConfigA");
    assert_eq!(
        config.at("script").str("class"),
        Some("Trino.Fixture.FixtureConfig")
    );
    let fields = config.arr("fields");
    assert_eq!(field(fields, "label").as_str(), Some("config_a"));
    assert_eq!(field(fields, "speed").as_f64(), Some(4.25));
    assert_eq!(field(fields, "maxCount").as_i64(), Some(8));
    // One ScriptableObject pointing at another.
    let (next, _, next_entry) = resolved_entry(&e, config_doc, field(fields, "nextConfig"));
    assert_eq!(next.path, "Assets/Data/ConfigB.asset");
    assert_eq!(next_entry.str("name"), Some("ConfigB"));

    let project = &e.project;
    assert_eq!(project.str("color_space"), Some("linear"));
    close(
        &nums(project.at("physics").at("gravity")),
        &[0.0, -9.81, 0.0],
        1e-6,
    );
    let tags = nums_or_strs(project.at("tags"));
    assert_eq!(tags.last(), Some(&"FixtureTag"));
    // The render pipeline asset is an exported document.
    let scene = doc(&e, SCENE);
    let (pipeline, _, _) = resolved_entry(&e, scene, project.at("render_pipeline").at("asset"));
    assert_eq!(pipeline.path, "Assets/Settings/FixtureURP.asset");
}

// ---------------------------------------------------------------------------
// The cases version 2 added (`Assets/Cases/`, `Assets/Scenes/CasesScene.unity`)
// ---------------------------------------------------------------------------

/// The prefab-instance record of the object at `path` (it is on the root).
fn instance_of<'a>(doc: &'a Document, path: &str) -> &'a Value {
    object(doc, path).at("instance")
}

fn properties(mods: &[Value]) -> Vec<&str> {
    mods.iter().map(|m| m.str("property").unwrap()).collect()
}

#[test]
fn an_override_whose_target_is_gone_is_kept_apart() {
    let e = load();
    let scene = doc(&e, CASES_SCENE);
    // The prefab lost its box collider and a child object after the scene
    // was saved: what the instance still says about them is not lost.
    let root = object(scene, "OrphanInstance");
    let instance = root.at("instance");
    assert_eq!(instance.str("asset_kind"), Some("prefab"));
    assert_eq!(
        properties(instance.arr("orphan_modifications")),
        [
            "m_Height",
            "m_LocalPosition.y",
            "m_Size.x",
            "m_Size.y",
            "m_Size.z"
        ]
    );
    // An orphan names no target (there is none), only the property and the
    // value; the override of the sphere that is still there is a modification.
    let orphan = &instance.arr("orphan_modifications")[0];
    assert!(orphan.get("target").is_none(), "{orphan:?}");
    assert_eq!(orphan.str("value"), Some("3"));
    let radius = instance
        .arr("modifications")
        .iter()
        .find(|m| m.str("property") == Some("m_Radius"))
        .expect("the override of the sphere that is still there");
    assert_eq!(radius.str("target_path"), Some("Part"));
    assert_eq!(radius.str("value"), Some("0.9"));
    // The members that are gone are not objects of the instance.
    assert!(scene.object_at("OrphanInstance/Part").is_some());
    assert!(scene.object_at("OrphanInstance/Doomed").is_none());
    assert!(
        root.arr("components")
            .iter()
            .all(|c| c.str("kind") != Some("box_collider"))
    );
}

#[test]
fn a_prefab_added_inside_an_instance_is_the_root_of_its_own() {
    let e = load();
    let scene = doc(&e, CASES_SCENE);
    let prefab_b = doc(&e, "Assets/Prefabs/PrefabB.prefab");
    let host = object(scene, "AddedNestedHost");
    let inner = object(scene, "AddedNestedHost/Extra/InnerB");
    let inner_id = inner.str("id").unwrap();

    // The outer instance lists it as an added object; the added object is
    // the root of an instance of PrefabB, renamed on the way.
    assert!(
        host.at("instance")
            .arr("added_objects")
            .iter()
            .any(|id| id.as_str() == Some(inner_id)),
        "{:?}",
        host.at("instance").arr("added_objects")
    );
    assert_eq!(inner.at("prefab").str("root"), Some(inner_id));
    assert_ne!(inner.str("id"), host.str("id"));
    let (asset_doc, asset_root) = resolved_object(&e, scene, inner.at("instance").at("asset"));
    assert_eq!(asset_doc.path, prefab_b.path);
    assert_eq!(asset_root.str("path"), Some("PrefabB"));
    // Its source is the root of PrefabB, not a member of the outer prefab.
    assert_eq!(inner.at("prefab").str("source"), asset_root.str("id"));
    assert_eq!(
        inner.at("instance").arr("modifications")[0].str("value"),
        Some("InnerB")
    );
    // Its members belong to it, not to the outer instance; the outer
    // instance's own PrefabB is still there.
    let leaf = object(scene, "AddedNestedHost/Extra/InnerB/Leaf");
    assert_eq!(leaf.at("prefab").str("root"), Some(inner_id));
    let outer_leaf = object(scene, "AddedNestedHost/PrefabB/Leaf");
    assert_eq!(
        outer_leaf.at("prefab").str("root"),
        host.str("id"),
        "the outer instance's nested prefab"
    );
}

#[test]
fn an_instance_of_a_prefab_that_is_gone_keeps_its_id_and_its_overrides() {
    let e = load();
    let scene = doc(&e, CASES_SCENE);
    let guid = "629a6ae59e6870651b4625284d61de21";
    let mut ids = Vec::new();
    for name in ["DoomedInstance", "DoomedInstanceToo"] {
        let path = format!("{name} (Missing Prefab with guid: {guid})");
        let root = object(scene, &path);
        let id = root.str("id").unwrap();
        // Unity gives the placeholder no id of its own (all zeros): it is the
        // instance's.
        assert!(id.ends_with("-0") && id != "0-0", "{id}");
        ids.push(id);
        let instance = root.at("instance");
        assert_eq!(instance.str("asset_kind"), Some("missing"));
        assert_eq!(instance.at("asset").at("missing").as_bool(), Some(true));
        assert!(instance.arr("modifications").is_empty());
        assert!(
            properties(instance.arr("orphan_modifications")).contains(&"m_LocalPosition.x"),
            "{instance:?}"
        );
        // The root is annotated like any other, with the root the instance
        // still stores for the asset.
        assert_eq!(root.at("prefab").str("root"), Some(id));
        assert_eq!(root.at("prefab").str("source"), Some("7464024051123647107"));
    }
    assert_ne!(ids[0], ids[1], "two missing instances are two objects");

    // The same inside a prefab asset: the id is the instance's file id.
    let host = doc(&e, "Assets/Cases/HostOfMissing.prefab");
    assert_eq!(host.json.arr("objects").len(), 2);
    let nested = host
        .json
        .arr("objects")
        .iter()
        .find(|o| o.at("instance").str("asset_kind") == Some("missing"))
        .expect("the nested instance of a prefab that is gone");
    assert_eq!(nested.at("prefab").str("root"), nested.str("id"));
    assert_eq!(
        nested.at("prefab").str("source"),
        Some("4596925932307956301")
    );
    assert_ne!(nested.str("id"), Some("0"));

    let manifest = e.manifest.arr("diagnostics");
    let missing = manifest
        .iter()
        .filter(|d| d.str("code") == Some("missing_reference"))
        .count();
    assert_eq!(
        missing, 4,
        "the two in the scene, the nested one, a script's"
    );
}

#[test]
fn a_controller_keeps_synced_layers_sub_machines_and_behaviours() {
    let e = load();
    let controller_doc = doc(&e, "Assets/Cases/CaseController.controller");
    let controller = entry(controller_doc, "controllers", "CaseController");
    let layers = controller.arr("layers");
    assert_eq!(layers.len(), 2);

    // The base layer: a state named with a `/` (escaped, like a path), a
    // behaviour on a state, a sub-machine with an entry and an exit.
    let machine = layers[0].at("machine");
    assert_eq!(layers[0].at("synced_layer").as_i64(), Some(-1));
    let states = machine.arr("states");
    assert_eq!(states[0].str("name"), Some("Idle"));
    assert_eq!(states[1].str("name"), Some("Run/Fast"));
    let to_fast = &states[0].arr("transitions")[0];
    assert_eq!(to_fast.str("to_state"), Some("Run\\/Fast"));
    assert_eq!(
        machine.arr("any_state_transitions")[0].str("to_state"),
        Some("Run\\/Fast")
    );
    let behaviour = &states[0].arr("behaviours")[0];
    assert_eq!(
        behaviour.at("script").str("class"),
        Some("Trino.Fixture.FixtureStateBehaviour")
    );
    assert_eq!(
        field(behaviour.arr("fields"), "label").as_str(),
        Some("idle")
    );
    assert_eq!(field(behaviour.arr("fields"), "amount").as_f64(), Some(2.5));
    assert_eq!(field(behaviour.arr("fields"), "times").as_i64(), Some(3));
    // A transition into a state of the sub-machine, and one into the machine.
    assert_eq!(
        states[0].arr("transitions")[1].str("to_state"),
        Some("Sub/Inner")
    );
    assert_eq!(
        states[1].arr("transitions")[0].str("to_machine"),
        Some("Sub")
    );

    let subs = machine.arr("machines");
    assert_eq!(subs.len(), 1);
    let sub = &subs[0];
    assert_eq!(sub.str("name"), Some("Sub"));
    assert_eq!(sub.str("default_state"), Some("Inner"));
    assert_eq!(
        sub.arr("entry_transitions")[0].str("to_state"),
        Some("Sub/Inner")
    );
    let exit = &sub.arr("exit_transitions")[0];
    assert_eq!(exit.str("to_state"), Some("Idle"));
    assert_eq!(exit.arr("conditions")[0].str("mode"), Some("if_not"));
    // A state of the sub-machine that leaves it (`to_exit`), and a behaviour
    // on the sub-machine itself.
    let inner = &sub.arr("states")[0];
    assert_eq!(
        inner.arr("transitions")[0].at("to_exit").as_bool(),
        Some(true)
    );
    assert_eq!(
        field(sub.arr("behaviours")[0].arr("fields"), "label").as_str(),
        Some("sub")
    );

    // The synced layer has no machine of its own: it names the layer it
    // follows and the motion and behaviours it puts in place of a state's.
    let synced = &layers[1];
    assert_eq!(synced.str("name"), Some("Synced"));
    assert!(synced.at("machine").is_null());
    assert_eq!(synced.at("synced_layer").as_i64(), Some(0));
    assert_eq!(synced.at("default_weight").as_f64(), Some(0.75));
    let overrides = synced.arr("state_overrides");
    assert_eq!(overrides.len(), 1);
    assert_eq!(overrides[0].str("state"), Some("Idle"));
    let clip = overrides[0].at("motion").at("clip");
    let (_, _, overriding) = resolved_entry(&e, controller_doc, clip);
    assert_eq!(overriding.str("name"), Some("CaseOverride"));
    assert_eq!(
        field(overrides[0].arr("behaviours")[0].arr("fields"), "label").as_str(),
        Some("synced")
    );
}

#[test]
fn every_clip_of_a_controller_is_sampled_on_every_rig_that_plays_it() {
    let e = load();
    let clips = |path: &str, name: &str| {
        let d = doc(&e, path);
        entry(d, "clips", name)
    };
    // CaseOverride is in no state of the base layer: only the synced layer's
    // override reaches it, and it is sampled all the same, on both rigs that
    // use the controller (the second one's script changes its hierarchy while
    // its copy wakes up: `rig_instance_differs`).
    for name in ["CaseOverride", "CaseSpin", "CaseBob"] {
        let clip = clips(&format!("Assets/Cases/{name}.anim"), name);
        let samples = clip.arr("samples");
        assert_eq!(samples.len(), 2, "{name}");
        let joints: Vec<usize> = samples.iter().map(|s| s.arr("joints").len()).collect();
        assert_eq!(joints, [3, 4], "{name}");
        assert!(samples.iter().all(|s| s.arr("missing_paths").is_empty()));
    }
    let diagnostics = e.manifest.arr("diagnostics");
    let differs = diagnostics
        .iter()
        .filter(|d| d.str("code") == Some("rig_instance_differs"))
        .count();
    assert_eq!(differs, 3);

    // A legacy clip (played by an `Animation` component) says so and has no
    // samples: nothing in a controller drives it.
    let legacy = clips("Assets/Cases/CaseLegacy.anim", "CaseLegacy");
    assert_eq!(legacy.at("legacy").as_bool(), Some(true));
    assert_eq!(legacy.str("wrap_mode"), Some("loop"));
    assert!(legacy.arr("samples").is_empty());
    let scene = doc(&e, CASES_SCENE);
    let holder = component(object(scene, "LegacyHolder"), "other");
    assert_eq!(holder.str("type"), Some("UnityEngine.Animation"));

    // A Humanoid clip that also drives a parameter of its Animator: the
    // muscles are counted, the parameter's curve is exported.
    let param = clips("Assets/Cases/HeroWalkParam.anim", "HeroWalkParam");
    assert_eq!(param.at("human_motion").as_bool(), Some(true));
    assert_eq!(param.at("skipped_curves").as_u64(), Some(130));
    let curves = param.arr("curves");
    assert_eq!(curves.len(), 1);
    assert_eq!(curves[0].str("property"), Some("SpeedParam"));
    assert_eq!(param.arr("samples").len(), 1);
}

#[test]
fn textures_from_a_package_tga_and_exr_are_copied_as_they_are() {
    let e = load();
    for (path, name, ext, magic, width, height) in [
        (
            "Assets/Textures/Gradient.tga",
            "Gradient",
            "tga",
            None,
            16,
            16,
        ),
        (
            "Assets/Textures/Sky.exr",
            "Sky",
            "exr",
            Some([0x76, 0x2f, 0x31, 0x01]),
            16,
            8,
        ),
        (
            "Packages/com.trino.fixture-art/Textures/PackagePixel.png",
            "PackagePixel",
            "png",
            Some([0x89, b'P', b'N', b'G']),
            8,
            8,
        ),
    ] {
        let d = doc(&e, path);
        let t = entry(d, "textures", name);
        assert_eq!(t.str("image_origin"), Some("source"), "{path}");
        assert_eq!(
            (
                t.at("source_width").as_u64(),
                t.at("source_height").as_u64()
            ),
            (Some(width), Some(height)),
            "{path}"
        );
        let image = t.str("image").unwrap();
        assert!(image.ends_with(&format!(".{ext}")), "{image}");
        let bytes = std::fs::read(e.dir.join(image)).unwrap();
        if let Some(magic) = magic {
            assert_eq!(bytes[..4], magic, "{path}");
        }
    }
    // The package's texture is in a package: its asset path is not where its
    // bytes were read from, and nothing in the export says where that was.
    let text = std::fs::read_to_string(e.dir.join("manifest.json")).unwrap();
    assert!(!text.contains("fixture-package"), "a machine path leaked");
}

#[test]
fn a_sprite_sheet_imported_below_its_source_keeps_the_source_s_pixels() {
    let e = load();
    let sheet = doc(&e, "Assets/Textures/SheetBig.png");
    let texture = entry(sheet, "textures", "SheetBig");
    // 64x32 on disk, imported at 32x16 (maximum size 32).
    assert_eq!(
        (
            texture.at("source_width").as_u64(),
            texture.at("source_height").as_u64()
        ),
        (Some(64), Some(32))
    );
    assert_eq!(
        (texture.at("width").as_u64(), texture.at("height").as_u64()),
        (Some(32), Some(16))
    );
    // Rects, borders and the scale are in the source's pixels, and agree:
    // a 32-pixel sprite at 32 pixels per unit is one unit wide.
    let left = entry(sheet, "sprites", "BigLeft");
    close(&nums(left.at("rect")), &[0.0, 0.0, 32.0, 32.0], 0.0);
    close(&nums(left.at("border")), &[4.0, 4.0, 4.0, 4.0], 0.0);
    assert_eq!(left.at("pixels_per_unit").as_f64(), Some(32.0));
    let right = entry(sheet, "sprites", "BigRight");
    close(&nums(right.at("rect")), &[32.0, 0.0, 32.0, 32.0], 0.0);
    close(&nums(right.at("pivot")), &[0.25, 0.75], 1e-7);
    assert_eq!(right.at("pixels_per_unit").as_f64(), Some(32.0));
}

#[test]
fn skinned_meshes_with_many_influences_no_influence_blend_shapes_and_32_bit_indices() {
    let e = load();
    let d = doc(&e, "Assets/Cases/SkinMany.asset");
    let streams = |name: &str| {
        let m = entry(d, "meshes", name);
        let bytes = e.read_bin(m.str("data").unwrap()).unwrap();
        (m, bytes)
    };

    // Six influences on a vertex: the weights are wider than four.
    let (many, bytes) = streams("SkinMany");
    assert_eq!(many.at("bones_per_vertex").as_u64(), Some(6));
    assert_eq!(many.at("bind_pose_count").as_u64(), Some(6));
    let t = tuxb::parse(&bytes).unwrap();
    let bix = t.stream(b"BIX ").unwrap();
    let bwt = t.stream(b"BWT ").unwrap();
    assert_eq!((bix.elem, bix.components, bix.count), (Elem::U16, 6, 4));
    assert_eq!((bwt.elem, bwt.components, bwt.count), (Elem::F32, 6, 4));
    for v in bwt.f32s().collect::<Vec<_>>().chunks(6) {
        assert!((v.iter().sum::<f32>() - 1.0).abs() < 1e-4, "{v:?}");
    }

    // A vertex that follows no bone: all its weights are 0, and it is said.
    let (_, bytes) = streams("SkinUnweighted");
    let t = tuxb::parse(&bytes).unwrap();
    let bwt = t.stream(b"BWT ").unwrap();
    let w: Vec<f32> = bwt.f32s().collect();
    assert!(
        w.chunks(bwt.components as usize)
            .any(|v| v.iter().all(|x| *x == 0.0)),
        "{w:?}"
    );
    let unweighted = e
        .manifest
        .arr("diagnostics")
        .iter()
        .filter(|x| x.str("code") == Some("unweighted_vertex"))
        .count();
    assert_eq!(unweighted, 1, "a mesh is written once, so said once");

    // Blend shapes: one frame, then two (their weights and stream indices),
    // with the normals' deltas on the first only.
    let (blend, bytes) = streams("SkinBlend");
    let shapes = blend.arr("blend_shapes");
    assert_eq!(shapes.len(), 2);
    assert_eq!(shapes[0].str("name"), Some("Smile"));
    assert_eq!(shapes[0].arr("frames").len(), 1);
    assert_eq!(shapes[1].str("name"), Some("Wide"));
    let frames: Vec<(u64, f64)> = shapes[1]
        .arr("frames")
        .iter()
        .map(|f| {
            (
                f.at("index").as_u64().unwrap(),
                f.at("weight").as_f64().unwrap(),
            )
        })
        .collect();
    assert_eq!(frames, [(1, 50.0), (2, 100.0)]);
    let t = tuxb::parse(&bytes).unwrap();
    for frame in 0..3 {
        let p = t.stream_at(b"BSDP", frame).unwrap();
        assert_eq!((p.elem, p.components, p.count), (Elem::F32, 3, 4));
    }
    assert!(t.stream_at(b"BSDN", 0).is_some());
    assert!(t.stream_at(b"BSDN", 1).is_none());

    // Indices that do not fit in 16 bits are 32-bit in Unity and say so; the
    // stream is `u32` either way.
    let (wide, bytes) = streams("Index32Quad");
    assert_eq!(wide.at("source_index_format").as_u64(), Some(32));
    assert_eq!(
        entry(d, "meshes", "SkinMany")
            .at("source_index_format")
            .as_u64(),
        Some(16)
    );
    let t = tuxb::parse(&bytes).unwrap();
    assert_eq!(t.stream(b"IDX ").unwrap().elem, Elem::U32);
}

#[test]
fn a_model_instance_that_removes_an_object_names_it() {
    let e = load();
    let model = doc(&e, "Assets/Models/ClusterModel.fbx");
    let part_b = object(model, "ClusterModel/PartB");
    let part_b_id = part_b.str("id").unwrap();

    // A prefab that is an instance of the model with PartB deleted: the
    // removal is on the instance, and PartB is not among the objects.
    let variant = doc(&e, "Assets/Cases/ClusterRemoved.prefab");
    let root = &variant.json.arr("objects")[0];
    assert_eq!(root.at("instance").str("asset_kind"), Some("model"));
    let removed = root.at("instance").arr("removed_objects");
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].str("target_path"), Some("PartB"));
    assert_eq!(removed[0].at("target").str("file_id"), Some(part_b_id));
    assert!(variant.object_at("ClusterRemoved/PartB").is_none());
    assert!(variant.object_at("ClusterRemoved/PartA").is_some());
    assert!(variant.object_at("ClusterRemoved/PartC").is_some());

    // The same removal made by a scene instance of the model itself.
    let scene = doc(&e, CASES_SCENE);
    let removed = instance_of(scene, "ClusterModelRemovedHere").arr("removed_objects");
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].str("target_path"), Some("PartC"));
    assert!(scene.object_at("ClusterModelRemovedHere/PartC").is_none());
    assert!(scene.object_at("ClusterModelRemovedHere/PartB").is_some());

    // The scene's instance of the variant: PartB is gone there as well, and
    // it inherits the removal instead of repeating it.
    assert!(scene.object_at("ClusterRemoved/PartB").is_none());
}

// ---------------------------------------------------------------------------
// Damaged copies
// ---------------------------------------------------------------------------

/// A copy of the fixture export under target/test-projects (never the
/// system temp dir).
fn damaged(name: &str) -> PathBuf {
    let dir = root()
        .join("target/test-projects")
        .join(format!("unity-export-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&fixture(), &dir);
    dir
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// The export-relative file of the document of `path`.
fn file_of(dir: &Path, path: &str) -> String {
    let export = Export::load(dir).unwrap();
    doc(&export, path).file.clone()
}

/// Rewrites a JSON file of the copy, canonically, after `change`.
fn edit(dir: &Path, file: &str, change: impl FnOnce(&mut Value)) {
    let path = dir.join(file);
    let mut value = json::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
    change(&mut value);
    std::fs::write(&path, json::to_canonical(&value)).unwrap();
}

/// Rewrites a file of the copy as text.
fn rewrite(dir: &Path, file: &str, change: impl FnOnce(String) -> String) {
    let path = dir.join(file);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, change(text)).unwrap();
}

fn member<'a>(value: &'a mut Value, key: &str) -> &'a mut Value {
    match value {
        Value::Obj(members) => members
            .iter_mut()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
            .unwrap_or_else(|| panic!("no member {key}")),
        other => panic!("{key} of {}", other.type_name()),
    }
}

fn items(value: &mut Value) -> &mut Vec<Value> {
    match value {
        Value::Arr(items) => items,
        other => panic!("items of {}", other.type_name()),
    }
}

fn object_mut<'a>(document: &'a mut Value, path: &str) -> &'a mut Value {
    items(member(document, "objects"))
        .iter_mut()
        .find(|o| o.str("path") == Some(path))
        .unwrap_or_else(|| panic!("no object at {path}"))
}

fn component_mut<'a>(object: &'a mut Value, kind: &str) -> &'a mut Value {
    items(member(object, "components"))
        .iter_mut()
        .find(|c| c.str("kind") == Some(kind))
        .unwrap_or_else(|| panic!("no {kind}"))
}

fn field_mut<'a>(fields: &'a mut Value, name: &str) -> &'a mut Value {
    let field = items(fields)
        .iter_mut()
        .find(|f| f.str("name") == Some(name))
        .unwrap_or_else(|| panic!("no field {name}"));
    member(field, "value")
}

fn named_mut<'a>(document: &'a mut Value, section: &str, name: &str) -> &'a mut Value {
    items(member(document, section))
        .iter_mut()
        .find(|e| e.str("name") == Some(name))
        .unwrap_or_else(|| panic!("no {name} in {section}"))
}

fn num(text: &str) -> Value {
    Value::Num(text.to_string())
}

/// Replaces a binary of the copy the way a (wrong) exporter would have
/// written it: under its own hash, listed in `bins`, named by the documents.
fn replace_bin(dir: &Path, old: &str, bytes: &[u8]) -> String {
    let new = sha256::bin_name(bytes);
    std::fs::remove_file(dir.join(format!("bin/{old}.tuxb"))).unwrap();
    std::fs::write(dir.join(format!("bin/{new}.tuxb")), bytes).unwrap();
    edit(dir, "manifest.json", |m| {
        let bins = items(member(m, "bins"));
        let bin = bins
            .iter_mut()
            .find(|b| b.str("hash") == Some(old))
            .expect("the binary is listed");
        *member(bin, "hash") = json::s(new.as_str());
        *member(bin, "bytes") = json::n(bytes.len() as u64);
        bins.sort_by(|a, b| a.str("hash").cmp(&b.str("hash")));
    });
    let export_files = Export::load(dir).map(|e| {
        e.documents
            .iter()
            .map(|d| d.file.clone())
            .collect::<Vec<_>>()
    });
    for file in export_files.unwrap() {
        rewrite(dir, &file, |text| text.replace(old, &new));
    }
    new
}

/// A binary of the copy with one stream's bytes changed.
fn with_stream(
    dir: &Path,
    hash: &str,
    tag: &[u8; 4],
    change: impl FnOnce(&mut Vec<u8>),
) -> Vec<u8> {
    let bytes = std::fs::read(dir.join(format!("bin/{hash}.tuxb"))).unwrap();
    let parsed = tuxb::parse(&bytes).unwrap();
    let mut changed = None;
    let mut change = Some(change);
    let data: Vec<Vec<u8>> = parsed
        .streams
        .iter()
        .map(|s| {
            let mut data = s.data.to_vec();
            if &s.tag == tag && s.index == 0 {
                (change.take().expect("one stream with the tag"))(&mut data);
                changed = Some(());
            }
            data
        })
        .collect();
    changed.unwrap_or_else(|| panic!("no stream {:?}", String::from_utf8_lossy(tag)));
    let streams: Vec<tuxb::StreamSource> = parsed
        .streams
        .iter()
        .zip(&data)
        .map(|(s, d)| (&s.tag, s.elem, s.components, s.index, d.as_slice()))
        .collect();
    tuxb::encode(parsed.kind, &streams)
}

/// The hash of the mesh or clip sample named `name` in the document of `path`.
fn data_of(dir: &Path, path: &str, section: &str, name: &str) -> String {
    let export = Export::load(dir).unwrap();
    let entry = entry(doc(&export, path), section, name);
    let data = match section {
        "clips" => entry.arr("samples")[0].str("data"),
        _ => entry.str("data"),
    };
    data.unwrap().to_string()
}

/// The copy must fail in `group` with `code`, on `file` (a prefix: a
/// renamed binary is named by its new hash).
#[track_caller]
fn fails(dir: &Path, group: &str, code: &str, file: &str) -> Report {
    let report = check(dir, &Options::default());
    assert!(!report.ok(), "the damaged export passed");
    assert_eq!(report.failed, Some(group), "{}", report.text());
    let issue = report
        .errors
        .iter()
        .find(|i| i.code == code)
        .unwrap_or_else(|| panic!("no {code}:\n{}", report.text()));
    assert_eq!(issue.group, group);
    assert!(
        issue.file.starts_with(file),
        "{code} names {:?}, not {file:?}",
        issue.file
    );
    assert!(!issue.message.is_empty());
    // The groups before it passed, and nothing after it ran.
    let position = trino_unity::check::GROUPS
        .iter()
        .position(|g| *g == group)
        .unwrap();
    assert_eq!(report.passed, trino_unity::check::GROUPS[..position]);
    assert!(
        report
            .text()
            .contains(&format!("FAILED in group `{group}`")),
        "{}",
        report.text()
    );
    let _ = std::fs::remove_dir_all(dir);
    report
}

#[test]
fn a_dangling_reference_fails_by_name() {
    // A reference to an object that is not in the scene.
    let dir = damaged("dangling-local");
    let scene = file_of(&dir, SCENE);
    edit(&dir, &scene, |d| {
        let script = component_mut(object_mut(d, "ScriptHost"), "script");
        let other = field_mut(member(script, "fields"), "otherObject");
        *member(other, "object") = json::s("999-0");
    });
    let report = fails(&dir, "references", "dangling_reference", &scene);
    let issue = report
        .errors
        .iter()
        .find(|i| i.code == "dangling_reference")
        .unwrap();
    assert!(issue.message.contains("999-0"), "{}", issue.message);

    // An asset reference to a sub-asset its document does not have.
    let dir = damaged("dangling-asset");
    edit(&dir, &scene, |d| {
        let script = component_mut(object_mut(d, "ScriptHost"), "script");
        let config = field_mut(member(script, "fields"), "configAsset");
        *member(config, "file_id") = json::s("12345");
    });
    fails(&dir, "references", "dangling_reference", &scene);

    // An asset that is neither exported nor listed in `external`.
    let dir = damaged("dangling-guid");
    edit(&dir, &scene, |d| {
        let script = component_mut(object_mut(d, "ScriptHost"), "script");
        let material = field_mut(member(script, "fields"), "materialAsset");
        *member(material, "guid") = json::s("ffffffffffffffffffffffffffffffff");
    });
    fails(&dir, "references", "dangling_reference", &scene);

    // A component reference whose `object` is not the component's owner.
    let dir = damaged("wrong-owner");
    edit(&dir, &scene, |d| {
        let host = object_mut(d, "ScriptHost").str("id").unwrap().to_string();
        let script = component_mut(object_mut(d, "ScriptHost"), "script");
        let collider = field_mut(member(script, "fields"), "otherCollider");
        *member(collider, "object") = json::s(host);
    });
    fails(&dir, "references", "wrong_owner", &scene);
}

#[test]
fn a_wrong_hash_fails_by_name() {
    let dir = damaged("hash");
    let hash = data_of(
        &dir,
        "Assets/Models/AsymmetricF.fbx",
        "meshes",
        "AsymmetricF",
    );
    let file = format!("bin/{hash}.tuxb");
    let path = dir.join(&file);
    let mut bytes = std::fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() ^= 0x01;
    std::fs::write(&path, bytes).unwrap();
    fails(&dir, "binaries", "hash_mismatch", &file);

    // A binary under its right hash that is not a container.
    let dir = damaged("not-a-container");
    let bytes = std::fs::read(dir.join(&file)).unwrap();
    replace_bin(&dir, &hash, &bytes[..bytes.len() - 8]);
    fails(&dir, "binaries", "bad_tuxb", "bin/");

    // A size in `bins` that is not the file's.
    let dir = damaged("bin-size");
    edit(&dir, "manifest.json", |m| {
        let bin = items(member(m, "bins"))
            .iter_mut()
            .find(|b| b.str("hash") == Some(hash.as_str()))
            .unwrap();
        *member(bin, "bytes") = num("1");
    });
    fails(&dir, "binaries", "bad_bin_size", &file);

    // A document that names a binary `bins` does not list.
    let dir = damaged("missing-bin");
    let model = file_of(&dir, "Assets/Models/AsymmetricF.fbx");
    edit(&dir, &model, |d| {
        *member(named_mut(d, "meshes", "AsymmetricF"), "data") =
            json::s("00000000000000000000000000000000");
    });
    fails(&dir, "binaries", "missing_bin", &model);
}

#[test]
fn an_index_out_of_range_fails_by_name() {
    let dir = damaged("index");
    let model = file_of(&dir, "Assets/Models/AsymmetricF.fbx");
    let hash = data_of(
        &dir,
        "Assets/Models/AsymmetricF.fbx",
        "meshes",
        "AsymmetricF",
    );
    // The mesh has 11 vertices: index 11 is the first one outside.
    let bytes = with_stream(&dir, &hash, b"IDX ", |data| {
        data[4 * 7..4 * 8].copy_from_slice(&11u32.to_le_bytes());
    });
    replace_bin(&dir, &hash, &bytes);
    let report = fails(&dir, "meshes", "index_out_of_range", &model);
    let issue = report
        .errors
        .iter()
        .find(|i| i.code == "index_out_of_range")
        .unwrap();
    assert!(issue.at.contains("meshes"), "{}", issue.at);

    // A submesh that reads past the index stream.
    let dir = damaged("submesh");
    edit(&dir, &model, |d| {
        let mesh = named_mut(d, "meshes", "AsymmetricF");
        let last = &mut items(member(mesh, "submeshes"))[1];
        *member(last, "index_count") = num("15");
    });
    fails(&dir, "meshes", "bad_submesh_range", &model);

    // A vertex count that is not the position stream's.
    let dir = damaged("vertex-count");
    edit(&dir, &model, |d| {
        *member(named_mut(d, "meshes", "AsymmetricF"), "vertex_count") = num("12");
    });
    fails(&dir, "meshes", "bad_stream_count", &model);

    // Skin weights that do not add up to 1, and a bone past the bind poses.
    let hero = file_of(&fixture(), "Assets/Models/HumanoidHero.fbx");
    let dir = damaged("weights");
    let hash = data_of(&dir, "Assets/Models/HumanoidHero.fbx", "meshes", "HeroBody");
    let bytes = with_stream(&dir, &hash, b"BWT ", |data| {
        data[..4].copy_from_slice(&0.9f32.to_le_bytes());
    });
    replace_bin(&dir, &hash, &bytes);
    fails(&dir, "meshes", "bad_weights", &hero);
    let dir = damaged("bone-index");
    let bytes = with_stream(&dir, &hash, b"BIX ", |data| {
        data[..2].copy_from_slice(&37u16.to_le_bytes());
    });
    replace_bin(&dir, &hash, &bytes);
    fails(&dir, "meshes", "bone_index_out_of_range", &hero);
}

#[test]
fn json_that_is_not_canonical_fails_by_name() {
    let scene = file_of(&fixture(), SCENE);

    // The same value with another indentation.
    let dir = damaged("indent");
    rewrite(&dir, "project.json", |text| {
        text.replace("\n  \"", "\n    \"")
    });
    fails(&dir, "text", "non_canonical_json", "project.json");

    // A number with a trailing zero: the same value, another text.
    let dir = damaged("float-text");
    rewrite(&dir, &scene, |text| {
        assert!(text.contains("0.258819073"));
        text.replace("0.258819073", "0.2588190730")
    });
    fails(&dir, "text", "non_canonical_json", &scene);

    // Keys out of order, and a key twice.
    let dir = damaged("key-order");
    rewrite(&dir, "manifest.json", |text| {
        let swapped = text.replacen("\"assets\":", "\"zz_assets\":", 1);
        assert_ne!(swapped, text);
        swapped
    });
    let report = check(&dir, &Options::default());
    assert!(
        !report.ok(),
        "a manifest with an unsorted, unknown key passed"
    );
    let _ = std::fs::remove_dir_all(&dir);

    let dir = damaged("unsorted");
    rewrite(&dir, "project.json", |text| {
        // Move the first member line to the end of the top-level object.
        let mut lines: Vec<&str> = text.lines().collect();
        let first = lines.remove(1);
        let last = lines.len() - 1;
        let with_comma = format!("{},", lines[last - 1]);
        let moved = first.trim_end_matches(',').to_string();
        let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        out[last - 1] = with_comma;
        out.insert(last, moved);
        out.join("\n") + "\n"
    });
    fails(&dir, "text", "unsorted_keys", "project.json");

    let dir = damaged("duplicate-key");
    rewrite(&dir, "project.json", |text| {
        let first = text.lines().nth(1).unwrap().to_string();
        text.replacen(&format!("{first}\n"), &format!("{first}\n{first}\n"), 1)
    });
    fails(&dir, "text", "duplicate_key", "project.json");

    // The file's frame: a BOM, CRLF line ends, no final newline, two.
    let dir = damaged("bom");
    rewrite(&dir, "project.json", |text| format!("\u{feff}{text}"));
    fails(&dir, "text", "bom", "project.json");
    let dir = damaged("crlf");
    rewrite(&dir, "project.json", |text| text.replace('\n', "\r\n"));
    fails(&dir, "text", "bad_line_ends", "project.json");
    let dir = damaged("no-newline");
    rewrite(&dir, "project.json", |text| text.trim_end().to_string());
    fails(&dir, "text", "bad_final_newline", "project.json");
    let dir = damaged("two-newlines");
    rewrite(&dir, "project.json", |text| text + "\n");
    fails(&dir, "text", "bad_final_newline", "project.json");

    // Not JSON at all: the line and the column are in the message.
    let dir = damaged("not-json");
    rewrite(&dir, &scene, |text| {
        text.replacen("\"guid\":", "\"guid\"", 1)
    });
    let report = fails(&dir, "text", "bad_json", &scene);
    assert!(
        report.errors[0].message.contains("line "),
        "{}",
        report.errors[0].message
    );

    // A required field gone, and a field of the wrong type.
    let dir = damaged("missing-field");
    edit(&dir, &scene, |d| {
        let Value::Obj(members) = object_mut(d, "RotatedBox") else {
            panic!()
        };
        members.retain(|(k, _)| k != "world");
    });
    fails(&dir, "text", "missing_field", &scene);
    let dir = damaged("bad-field");
    edit(&dir, &scene, |d| {
        *member(object_mut(d, "RotatedBox"), "name") = num("7");
    });
    fails(&dir, "text", "bad_field", &scene);
}

#[test]
fn a_manifest_that_does_not_match_the_folder_fails_by_name() {
    let scene = file_of(&fixture(), SCENE);

    let dir = damaged("version");
    edit(&dir, "manifest.json", |m| {
        *member(m, "format_version") = num("3")
    });
    fails(&dir, "manifest", "unknown_version", "manifest.json");

    let dir = damaged("format");
    edit(&dir, "manifest.json", |m| {
        *member(m, "format") = json::s("something-else")
    });
    fails(&dir, "manifest", "unknown_format", "manifest.json");

    let dir = damaged("no-manifest");
    std::fs::remove_file(dir.join("manifest.json")).unwrap();
    fails(&dir, "manifest", "missing_manifest", "manifest.json");

    let dir = damaged("missing-document");
    std::fs::remove_file(dir.join(&scene)).unwrap();
    fails(&dir, "manifest", "missing_file", &scene);

    let dir = damaged("unlisted");
    std::fs::write(dir.join("prefabs/Stray.json"), "{}\n").unwrap();
    fails(&dir, "manifest", "unlisted_file", "prefabs/Stray.json");

    // An exporter that reported an error wrote an export nobody should read.
    let dir = damaged("error-diagnostic");
    edit(&dir, "manifest.json", |m| {
        let diagnostics = items(member(m, "diagnostics"));
        let mut error = diagnostics[0].clone();
        *member(&mut error, "severity") = json::s("error");
        *member(&mut error, "code") = json::s("unreadable_asset");
        *member(&mut error, "where") = json::s("Assets/Broken.asset");
        diagnostics.insert(0, error);
    });
    fails(&dir, "manifest", "error_diagnostic", "manifest.json");

    // A document that says another path than the manifest lists for it.
    let dir = damaged("mismatch");
    edit(&dir, &scene, |d| {
        *member(d, "path") = json::s("Assets/Scenes/Other.unity")
    });
    fails(&dir, "manifest", "manifest_mismatch", &scene);
}

#[test]
fn broken_ids_and_transforms_fail_by_name() {
    let scene = file_of(&fixture(), SCENE);

    let dir = damaged("duplicate-id");
    edit(&dir, &scene, |d| {
        let id = object_mut(d, "Sibling").str("id").unwrap().to_string();
        *member(object_mut(d, "Sibling#1"), "id") = json::s(id);
    });
    fails(&dir, "ids", "duplicate_id", &scene);

    // A child written before its parent.
    let dir = damaged("order");
    edit(&dir, &scene, |d| {
        let objects = items(member(d, "objects"));
        let parent = objects
            .iter()
            .position(|o| o.str("path") == Some("NonUniformParent"))
            .unwrap();
        objects.swap(parent, parent + 1);
    });
    fails(&dir, "ids", "bad_parent", &scene);

    // A path that is not what the names and the sibling order give.
    let dir = damaged("path");
    edit(&dir, &scene, |d| {
        *member(object_mut(d, "Sibling#1"), "path") = json::s("Sibling#2");
    });
    fails(&dir, "ids", "bad_path", &scene);

    // A section out of its file-id order.
    let dir = damaged("section-order");
    let sheet = file_of(&dir, "Assets/Textures/SpriteSheet.png");
    edit(&dir, &sheet, |d| items(member(d, "sprites")).reverse());
    fails(&dir, "ids", "unsorted_section", &sheet);

    // A world matrix that is not the chain of local values.
    let dir = damaged("world");
    edit(&dir, &scene, |d| {
        items(member(object_mut(d, "RotatedBox"), "world"))[3] = num("2.5");
    });
    let report = fails(&dir, "transforms", "world_mismatch", &scene);
    let export = load();
    let rotated = object(doc(&export, SCENE), "RotatedBox")
        .str("id")
        .unwrap()
        .to_string();
    assert_eq!(report.errors[0].at, rotated);

    let dir = damaged("quaternion");
    edit(&dir, &scene, |d| {
        let local = member(object_mut(d, "RotatedBox"), "local");
        items(member(local, "r"))[3] = num("2");
    });
    fails(&dir, "transforms", "bad_quaternion", &scene);

    let dir = damaged("nan");
    edit(&dir, &scene, |d| {
        let local = member(object_mut(d, "RotatedBox"), "local");
        items(member(local, "t"))[0] = json::s("NaN");
    });
    fails(&dir, "transforms", "non_finite_transform", &scene);
}

#[test]
fn broken_prefab_annotations_fail_by_name() {
    let scene = file_of(&fixture(), SCENE);

    // An override whose path is not where its target is in the asset.
    let dir = damaged("target-path");
    edit(&dir, &scene, |d| {
        let instance = member(object_mut(d, "PrefabA_Renamed"), "instance");
        let first = &mut items(member(instance, "modifications"))[0];
        *member(first, "target_path") = json::s("PrefabB/Elsewhere");
    });
    fails(&dir, "prefabs", "bad_target_path", &scene);

    // An override on an object the asset does not have: a reference that
    // names nothing, caught with the other references.
    let dir = damaged("target");
    edit(&dir, &scene, |d| {
        let instance = member(object_mut(d, "PrefabA_Renamed"), "instance");
        let first = &mut items(member(instance, "modifications"))[0];
        *member(member(first, "target"), "file_id") = json::s("424242");
    });
    fails(&dir, "references", "dangling_reference", &scene);

    // An override whose target is an object of the scene, not of the asset.
    let dir = damaged("local-target");
    edit(&dir, &scene, |d| {
        let other = object_mut(d, "RotatedBox").str("id").unwrap().to_string();
        let instance = member(object_mut(d, "PrefabA_Renamed"), "instance");
        let first = &mut items(member(instance, "modifications"))[0];
        *member(first, "target") = json::obj([
            ("object", json::s(other)),
            ("type", json::s("UnityEngine.Transform")),
        ]);
    });
    fails(&dir, "prefabs", "dangling_target", &scene);

    // A member whose source is not an object of the instance's asset.
    let dir = damaged("source");
    edit(&dir, &scene, |d| {
        let leaf = object_mut(d, "PrefabA_Renamed/PrefabB/Leaf");
        *member(member(leaf, "prefab"), "source") = json::s("424242");
    });
    fails(&dir, "prefabs", "dangling_source", &scene);

    // A member that names a root which is not an instance.
    let dir = damaged("root");
    edit(&dir, &scene, |d| {
        let other = object_mut(d, "RotatedBox").str("id").unwrap().to_string();
        let leaf = object_mut(d, "PrefabA_Renamed/Extra");
        *member(member(leaf, "prefab"), "root") = json::s(other);
    });
    fails(&dir, "prefabs", "bad_prefab_root", &scene);

    // An "added" object that is a member of the instance.
    let dir = damaged("added");
    edit(&dir, &scene, |d| {
        let extra = object_mut(d, "PrefabA_Renamed/Extra")
            .str("id")
            .unwrap()
            .to_string();
        let instance = member(object_mut(d, "PrefabA_Renamed"), "instance");
        items(member(instance, "added_objects")).push(json::s(extra));
    });
    fails(&dir, "prefabs", "bad_added", &scene);

    // Version 2: the root of an instance added inside another one says it is
    // the root of its own, not of the outer instance.
    let cases = file_of(&fixture(), CASES_SCENE);
    let dir = damaged("added-root");
    edit(&dir, &cases, |d| {
        let host = object_mut(d, "AddedNestedHost")
            .str("id")
            .unwrap()
            .to_string();
        let inner = object_mut(d, "AddedNestedHost/Extra/InnerB");
        *member(member(inner, "prefab"), "root") = json::s(host);
    });
    fails(&dir, "prefabs", "bad_prefab_root", &cases);

    // The root of an instance whose prefab is gone is annotated all the same.
    let dir = damaged("missing-root");
    edit(&dir, &cases, |d| {
        let other = object_mut(d, "OrphanInstance")
            .str("id")
            .unwrap()
            .to_string();
        let name = "DoomedInstance (Missing Prefab with guid: 629a6ae59e6870651b4625284d61de21)";
        *member(member(object_mut(d, name), "prefab"), "root") = json::s(other);
    });
    fails(&dir, "prefabs", "bad_prefab_root", &cases);
}

#[test]
fn broken_animation_and_media_fail_by_name() {
    let clips = file_of(&fixture(), "Assets/Animations/HeroWalk.anim");
    let controller = file_of(&fixture(), "Assets/Animations/HeroController.controller");
    let sheet = file_of(&fixture(), "Assets/Textures/SpriteSheet.png");

    // A frame count that is not floor(length × rate + 0.5) + 1.
    let dir = damaged("frame-count");
    edit(&dir, &clips, |d| {
        let clip = named_mut(d, "clips", "HeroWalk");
        *member(&mut items(member(clip, "samples"))[0], "frame_count") = num("15");
    });
    fails(&dir, "animation", "bad_frame_count", &clips);

    // Joints that are not the rig's subtree.
    let dir = damaged("joints");
    edit(&dir, &clips, |d| {
        let clip = named_mut(d, "clips", "HeroWalk");
        items(member(&mut items(member(clip, "samples"))[0], "joints")).pop();
    });
    fails(&dir, "animation", "bad_joints", &clips);

    // A length that asks for more frames than the stream has.
    let dir = damaged("sample-count");
    edit(&dir, &clips, |d| {
        let clip = named_mut(d, "clips", "HeroWalk");
        *member(clip, "length") = num("1");
        *member(&mut items(member(clip, "samples"))[0], "frame_count") = num("31");
    });
    fails(&dir, "animation", "bad_sample_count", &clips);

    // A sampled rotation that is not a unit quaternion.
    let dir = damaged("sample-rotation");
    let hash = data_of(&dir, "Assets/Animations/HeroWalk.anim", "clips", "HeroWalk");
    let bytes = with_stream(&dir, &hash, b"TRS ", |data| {
        data[4 * 6..4 * 7].copy_from_slice(&3.0f32.to_le_bytes());
    });
    replace_bin(&dir, &hash, &bytes);
    fails(&dir, "animation", "bad_sample_rotation", &clips);

    // A transition to a state its layer does not have, a condition on a
    // parameter the controller does not have.
    let dir = damaged("state");
    edit(&dir, &controller, |d| {
        let c = named_mut(d, "controllers", "HeroController");
        let machine = member(&mut items(member(c, "layers"))[0], "machine");
        let state = &mut items(member(machine, "states"))[0];
        *member(&mut items(member(state, "transitions"))[0], "to_state") = json::s("Nowhere");
    });
    fails(&dir, "animation", "dangling_state", &controller);
    let dir = damaged("parameter");
    edit(&dir, &controller, |d| {
        let c = named_mut(d, "controllers", "HeroController");
        let machine = member(&mut items(member(c, "layers"))[0], "machine");
        let any = &mut items(member(machine, "any_state_transitions"))[0];
        *member(&mut items(member(any, "conditions"))[0], "parameter") = json::s("Fly");
    });
    fails(&dir, "animation", "dangling_parameter", &controller);

    // A sprite outside its texture, an image that is not an image, and a
    // size that is not the PNG's.
    let dir = damaged("sprite");
    edit(&dir, &sheet, |d| {
        items(member(named_mut(d, "sprites", "TileBlue"), "rect"))[0] = num("24");
    });
    fails(&dir, "media", "sprite_out_of_bounds", &sheet);
    let dir = damaged("image");
    let image = sheet.replace(".json", ".png");
    std::fs::write(dir.join(&image), b"not a picture").unwrap();
    fails(&dir, "media", "bad_image", &sheet);
    let dir = damaged("image-size");
    edit(&dir, &sheet, |d| {
        *member(named_mut(d, "textures", "SpriteSheet"), "source_width") = num("64");
    });
    fails(&dir, "media", "bad_image", &sheet);
}

#[test]
fn two_exports_that_differ_fail_the_determinism_group() {
    let dir = damaged("differs");
    // Still a valid export on its own: another time scale.
    edit(&dir, "project.json", |p| {
        *member(member(p, "time"), "time_scale") = num("2")
    });
    let alone = check(&dir, &Options::default());
    assert!(alone.ok(), "{}", alone.text());

    let report = check(
        &fixture(),
        &Options {
            against: Some(dir.clone()),
        },
    );
    assert_eq!(report.failed, Some("determinism"), "{}", report.text());
    assert_eq!(report.errors.len(), 1);
    assert_eq!(report.errors[0].code, "differs");
    assert_eq!(report.errors[0].file, "project.json");

    // The same through the command: a failing exit and the group's name.
    let o = xtask(&[
        "unity",
        "check-export",
        "tools/unity/fixture-export",
        "--against",
        dir.to_str().unwrap(),
        "--json",
    ]);
    assert!(!o.status.success());
    let r: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(r["ok"], false);
    assert_eq!(r["failed"], "determinism");
    assert_eq!(r["errors"][0]["code"], "differs");
    assert_eq!(r["errors"][0]["file"], "project.json");

    // A file only one of them has.
    std::fs::remove_file(dir.join("project.json")).unwrap();
    let report = check(
        &fixture(),
        &Options {
            against: Some(dir.clone()),
        },
    );
    assert!(report.has("differs"));
    let _ = std::fs::remove_dir_all(&dir);
}
