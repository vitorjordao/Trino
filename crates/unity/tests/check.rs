//! An export written by hand, from `docs/unity/EXPORT_FORMAT.md` alone: the
//! validator must accept what the spec describes without Unity's exporter in
//! the loop, read it back through [`Export`], and name each damage.
//!
//! The export of the real fixture project is checked in `xtask`
//! (`xtask/tests/unity_export.rs`).

use std::path::{Path, PathBuf};

use trino_unity::json::{self, Value, n, obj, s};
use trino_unity::tuxb::{self, Elem};
use trino_unity::{Export, Options, Resolved, check, sha256};

const SCENE_GUID: &str = "11111111111111111111111111111111";
const MESH_GUID: &str = "22222222222222222222222222222222";
const SCENE_FILE: &str = "scenes/Hand.11111111111111111111111111111111.json";
const MESH_FILE: &str = "meshes/Tri.22222222222222222222222222222222.json";

fn num(text: &str) -> Value {
    Value::Num(text.to_string())
}

fn nums(texts: &[&str]) -> Value {
    Value::Arr(texts.iter().map(|t| num(t)).collect())
}

fn list(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Arr(items.into_iter().collect())
}

fn bounds() -> Value {
    obj([
        ("center", nums(&["0.5", "0.5", "0"])),
        ("extents", nums(&["0.5", "0.5", "0"])),
    ])
}

/// A triangle: three positions and their indices (`index` is the last one).
fn triangle(last_index: u32) -> Vec<u8> {
    let positions: Vec<u8> = [0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let indices: Vec<u8> = [0u32, 1, last_index]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    tuxb::encode(
        tuxb::KIND_MESH,
        &[
            (b"POS ", Elem::F32, 3, 0, &positions),
            (b"IDX ", Elem::U32, 1, 0, &indices),
        ],
    )
}

/// What a writer that follows the spec would write: a scene with a turned,
/// scaled parent and a child that shows a mesh of another document.
struct Hand {
    child_world: Vec<&'static str>,
    last_index: u32,
}

impl Default for Hand {
    fn default() -> Self {
        Hand {
            // The parent is at (1, 0, 0), turned 90° about Y and scaled by 2;
            // the child sits one unit along the parent's Z, which is world X.
            child_world: vec!["0", "0", "2", "3", "0", "2", "0", "0", "-2", "0", "0", "0"],
            last_index: 2,
        }
    }
}

impl Hand {
    fn write(&self, name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-projects")
            .join(format!("unity-hand-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in ["scenes", "meshes", "bin"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }

        let bin = triangle(self.last_index);
        let hash = sha256::bin_name(&bin);
        std::fs::write(dir.join(format!("bin/{hash}.tuxb")), &bin).unwrap();

        let mesh_ref = obj([
            ("guid", s(MESH_GUID)),
            ("file_id", s("4300000")),
            ("type", s("UnityEngine.Mesh")),
        ]);
        let scene = obj([
            ("kind", s("scenes")),
            ("guid", s(SCENE_GUID)),
            ("path", s("Assets/Hand.unity")),
            ("importer", s("DefaultImporter")),
            ("render_settings", obj::<&str>([])),
            ("lighting", Value::Null),
            (
                "objects",
                list([
                    obj([
                        ("id", s("10-0")),
                        ("name", s("Turned")),
                        ("path", s("Turned")),
                        ("parent", Value::Null),
                        (
                            "local",
                            obj([
                                ("t", nums(&["1", "0", "0"])),
                                ("r", nums(&["0", "0.707106769", "0", "0.707106769"])),
                                ("s", nums(&["2", "2", "2"])),
                            ]),
                        ),
                        (
                            "world",
                            nums(&["0", "0", "2", "1", "0", "2", "0", "0", "-2", "0", "0", "0"]),
                        ),
                    ]),
                    obj([
                        ("id", s("20-0")),
                        ("name", s("Child")),
                        ("path", s("Turned/Child")),
                        ("parent", s("10-0")),
                        (
                            "local",
                            obj([
                                ("t", nums(&["0", "0", "1"])),
                                ("r", nums(&["0", "0", "0", "1"])),
                                ("s", nums(&["1", "1", "1"])),
                            ]),
                        ),
                        ("world", nums(&self.child_world)),
                        (
                            "components",
                            list([obj([
                                ("id", s("21-0")),
                                ("kind", s("mesh_filter")),
                                ("type", s("UnityEngine.MeshFilter")),
                                ("props", obj([("mesh", mesh_ref)])),
                            ])]),
                        ),
                    ]),
                ]),
            ),
        ]);
        let mesh = obj([
            ("kind", s("meshes")),
            ("guid", s(MESH_GUID)),
            ("path", s("Assets/Tri.asset")),
            ("importer", s("NativeFormatImporter")),
            ("main", s("4300000")),
            (
                "meshes",
                list([obj([
                    ("file_id", s("4300000")),
                    ("name", s("Tri")),
                    ("origin", s("asset")),
                    ("readable", Value::Bool(true)),
                    ("vertex_count", n(3)),
                    ("index_count", n(3)),
                    ("source_index_format", n(16)),
                    ("bones_per_vertex", n(0)),
                    ("bind_pose_count", n(0)),
                    ("bounds", bounds()),
                    ("data", s(hash.as_str())),
                    (
                        "submeshes",
                        list([obj([
                            ("index_start", n(0)),
                            ("index_count", n(3)),
                            ("topology", s("triangles")),
                            ("bounds", bounds()),
                        ])]),
                    ),
                ])]),
            ),
        ]);
        let project = obj([
            ("color_space", s("linear")),
            (
                "render_pipeline",
                obj([("asset", Value::Null), ("name", s("builtin"))]),
            ),
            (
                "physics",
                obj([
                    ("gravity", nums(&["0", "-9.81", "0"])),
                    ("default_solver_iterations", n(6)),
                    ("bounce_threshold", n(2)),
                    ("sleep_threshold", num("0.005")),
                    ("default_contact_offset", num("0.01")),
                    ("queries_hit_triggers", Value::Bool(true)),
                    ("auto_sync_transforms", Value::Bool(false)),
                    ("simulation_mode", s("fixed_update")),
                ]),
            ),
            (
                "time",
                obj([
                    ("fixed_timestep", num("0.02")),
                    ("maximum_allowed_timestep", num("0.333333343")),
                    ("time_scale", n(1)),
                ]),
            ),
            (
                "layers",
                list((0..32).map(|i| s(if i == 0 { "Default" } else { "" }))),
            ),
            ("collision_matrix", list((0..32).map(|_| n(4294967295)))),
            ("tags", list([s("Untagged")])),
            (
                "sorting_layers",
                list([obj([("name", s("Default")), ("unique_id", n(0))])]),
            ),
            ("quality", obj([("current", n(0)), ("levels", list([]))])),
        ]);
        let manifest = obj([
            ("format", s("trino-unity-export")),
            ("format_version", n(1)),
            ("format_revision", n(0)),
            ("exporter_version", s("by-hand")),
            ("unity_version", s("none")),
            ("product_name", s("Hand")),
            ("commit", Value::Null),
            ("roots", list([s("Assets")])),
            (
                "scenes",
                list([obj([
                    ("guid", s(SCENE_GUID)),
                    ("path", s("Assets/Hand.unity")),
                    ("file", s(SCENE_FILE)),
                    ("build_index", n(0)),
                    ("name", s("Hand")),
                ])]),
            ),
            (
                "assets",
                list([obj([
                    ("guid", s(MESH_GUID)),
                    ("path", s("Assets/Tri.asset")),
                    ("file", s(MESH_FILE)),
                    ("kind", s("meshes")),
                    ("main", s("4300000")),
                    ("main_type", s("UnityEngine.Mesh")),
                ])]),
            ),
            ("external", list([])),
            (
                "bins",
                list([obj([
                    ("hash", s(hash.as_str())),
                    ("bytes", n(bin.len() as u64)),
                    ("kind", s("mesh")),
                ])]),
            ),
            ("diagnostics", list([])),
        ]);
        for (file, value) in [
            ("manifest.json", &manifest),
            ("project.json", &project),
            (SCENE_FILE, &scene),
            (MESH_FILE, &mesh),
        ] {
            std::fs::write(dir.join(file), json::to_canonical(value)).unwrap();
        }
        dir
    }
}

fn remove(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_export_written_from_the_spec_passes_and_reads_back() {
    let dir = Hand::default().write("ok");
    let report = check(&dir, &Options::default());
    assert!(report.ok(), "{}", report.text());
    assert_eq!(report.passed.len(), 10, "every group but determinism");
    assert!(report.warnings.is_empty(), "{}", report.text());
    let sum = report.summary.as_ref().unwrap();
    assert_eq!((sum.scenes, sum.objects, sum.components), (1, 2, 1));
    assert_eq!((sum.meshes, sum.vertices, sum.indices), (1, 3, 3));
    assert_eq!(sum.references["asset"], 1);

    // The report is canonical JSON of its own.
    let text = report.json();
    assert_eq!(json::to_canonical(&json::parse(&text).unwrap()), text);

    // The same folder as data: the child's mesh, through to its vertices.
    let export = Export::load(&dir).unwrap();
    let scene = export.document(SCENE_GUID).unwrap();
    assert!(scene.is_scene());
    assert_eq!(export.scenes().count(), 1);
    assert_eq!(scene.subtree("10-0"), ["10-0", "20-0"]);
    let child = scene.object_at("Turned/Child").unwrap();
    let (owner, filter) = scene.component("21-0").unwrap();
    assert_eq!(owner.str("id"), child.str("id"));
    let Some(Resolved::Entry {
        doc,
        section,
        entry,
    }) = export.resolve(scene, filter.at("props").at("mesh"))
    else {
        panic!("the mesh reference does not resolve");
    };
    assert_eq!((doc.path.as_str(), section), ("Assets/Tri.asset", "meshes"));
    let bytes = export.read_bin(entry.str("data").unwrap()).unwrap();
    let mesh = tuxb::parse(&bytes).unwrap();
    assert_eq!(mesh.stream(b"POS ").unwrap().f32s().count(), 9);
    assert_eq!(
        mesh.stream(b"IDX ").unwrap().u32s().collect::<Vec<_>>(),
        [0, 1, 2]
    );

    // Two writes of the same thing are the same bytes.
    let again = Hand::default().write("again");
    let both = check(
        &dir,
        &Options {
            against: Some(again.clone()),
        },
    );
    assert!(both.ok(), "{}", both.text());
    assert_eq!(both.passed.last(), Some(&"determinism"));
    remove(&dir);
    remove(&again);
}

#[test]
fn each_damage_is_named_with_its_file_and_its_id() {
    // A child whose world matrix forgets the parent's scale.
    let dir = Hand {
        child_world: vec!["0", "0", "1", "2", "0", "1", "0", "0", "-1", "0", "0", "0"],
        ..Hand::default()
    }
    .write("world");
    let report = check(&dir, &Options::default());
    assert_eq!(report.failed, Some("transforms"), "{}", report.text());
    assert_eq!(report.errors.len(), 1);
    let issue = &report.errors[0];
    assert_eq!(
        (issue.code, issue.file.as_str(), issue.at.as_str()),
        ("world_mismatch", SCENE_FILE, "20-0")
    );
    assert_eq!(report.passed, ["manifest", "text", "ids"]);
    remove(&dir);

    // A triangle that names a fourth vertex.
    let dir = Hand {
        last_index: 3,
        ..Hand::default()
    }
    .write("index");
    let report = check(&dir, &Options::default());
    assert_eq!(report.failed, Some("meshes"), "{}", report.text());
    assert!(report.has("index_out_of_range"));
    assert_eq!(report.errors[0].file, MESH_FILE);
    assert!(
        report.errors[0].at.ends_with("4300000"),
        "{}",
        report.errors[0].at
    );
    remove(&dir);

    // A binary changed after it was named.
    let dir = Hand::default().write("hash");
    let bin = std::fs::read_dir(dir.join("bin"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut bytes = std::fs::read(&bin).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x80;
    std::fs::write(&bin, bytes).unwrap();
    let report = check(&dir, &Options::default());
    assert_eq!(report.failed, Some("binaries"), "{}", report.text());
    assert!(report.has("hash_mismatch"));
    remove(&dir);

    // A folder that is not an export.
    let dir = Hand::default().write("empty");
    std::fs::remove_file(dir.join("manifest.json")).unwrap();
    let report = check(&dir, &Options::default());
    assert_eq!(report.failed, Some("manifest"));
    assert!(report.has("missing_manifest"));
    assert!(report.summary.is_none());
    assert!(Export::load(&dir).is_err());
    remove(&dir);
}
