//! The `masks` stage of the scene products (issue #372, ADR 0128): automatic
//! masks from the placed scene, paint over them, a mask per instance on the
//! PC and the Web, a recoloured copy on a console, and the `PNTM` chunk of a
//! baked scene.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use trino_asset_pipeline::Manifest;
use trino_asset_pipeline::model::{ModelOptions, bake_model};
use trino_asset_pipeline::paint::{Channel, Paint, PaintMesh, Texel, Where, fill};
use trino_asset_pipeline::products::{self, Edit, Kind, MapMeshes, Products, Request, Stages};
use trino_core::asset_id;
use trino_core::paint::MaskBlob;
use trino_core::render3d::Mesh;
use trino_core::scene::{BakedScene, TSCN_PAINT_VERSION, mask_of};
use trino_scene::bake::to_tscn_of;
use trino_scene::{Library, Resolved, Scene, Target, resolve_for};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A scratch project folder with the paint files of one test.
fn project(test: &str) -> PathBuf {
    let dir = repo().join("target/test-projects/paint").join(test);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("paint/s")).unwrap();
    dir
}

fn baked(dir: &Path, name: &str, prim: &str) -> Vec<u8> {
    let path = dir.join(format!("{name}.prim.ron"));
    std::fs::write(&path, prim).unwrap();
    bake_model(&path, &ModelOptions::default()).unwrap()
}

const BOX: &str = "(shape: Box(size: (2.0, 2.0, 2.0)), color: (200, 180, 160, 255), pivot: Bottom)";
const SLAB: &str =
    "(shape: Box(size: (20.0, 1.0, 20.0)), color: (100, 120, 90, 255), pivot: Bottom)";

fn models(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    BTreeMap::from([
        ("models/box".to_string(), baked(dir, "box", BOX)),
        ("models/slab".to_string(), baked(dir, "slab", SLAB)),
    ])
}

/// The ground's top is at `ground`.
fn scene(ground: f32, entities: &str) -> Scene {
    let text = format!(
        r#"(version: 18, name: "s", entities: [
    (name: "ground", static: true, transform: (pos: (0.0, {:?}, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/slab"))),
    {entities}
])"#,
        ground - 1.0
    );
    Scene::from_ron(&text).unwrap()
}

fn house(name: &str, x: f32, extra: &str) -> String {
    format!(
        r#"(name: "{name}", transform: (pos: ({x:?}, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/box")), {extra}),"#
    )
}

fn make(
    dir: &Path,
    scene: &Scene,
    models: &BTreeMap<String, Vec<u8>>,
    target: Target,
) -> (Resolved, Products) {
    let lib = Library::default();
    let manifest = Manifest::load(&repo().join("assets/manifest.toml")).unwrap();
    let meshes = MapMeshes {
        models,
        project: dir,
    };
    let resolved = resolve_for(scene, &lib, 0.0, target);
    let req = Request {
        scene: "s",
        target,
        lib: &lib,
        manifest: &manifest,
        meshes: &meshes,
        stages: Stages::ALL,
        cancel: None,
    };
    let made = products::generate(&resolved, &req);
    (resolved, made)
}

/// Each painted item's mask, by item name.
fn masks(resolved: &Resolved, made: &Products) -> BTreeMap<String, Vec<[u8; 4]>> {
    made.edits
        .iter()
        .filter_map(|(item, edit)| {
            let Edit::Mask { blob } = edit else {
                return None;
            };
            let mask = MaskBlob::parse(&made.blobs[*blob].bytes).unwrap();
            let name = resolved.items[*item as usize].name.clone();
            Some((name, mask.surf.to_vec()))
        })
        .collect()
}

/// The dirt of each vertex at height `y` of the box.
fn dirt_at(tmdl: &[u8], surf: &[[u8; 4]], y: f32) -> Vec<u8> {
    let mesh = PaintMesh::from_tmdl(tmdl).unwrap();
    assert_eq!(mesh.positions.len(), surf.len());
    (mesh.positions.iter().zip(surf))
        .filter(|(p, _)| (p[1] - y).abs() < 1e-3)
        .map(|(_, s)| s[1])
        .collect()
}

#[test]
fn auto_masks_follow_the_ground() {
    let dir = project("ground");
    let models = models(&dir);
    let auto = "auto_masks: [Ground(height: 1.0)]";
    let level = |ground: f32| {
        let s = scene(ground, &house("house", 0.0, auto));
        let (resolved, made) = make(&dir, &s, &models, Target::Pc);
        assert!(made.problems.is_empty(), "{:?}", made.problems);
        masks(&resolved, &made).remove("house")
    };
    // The foot of the wall stands on the ground; its top is a metre past the
    // mask's height.
    let flush = level(0.0).expect("a mask");
    let foot = dirt_at(&models["models/box"], &flush, 0.0);
    assert!(foot.iter().all(|&d| d == 255), "{foot:?}");
    assert!(
        dirt_at(&models["models/box"], &flush, 2.0)
            .iter()
            .all(|&d| d == 0)
    );
    // The ground half a metre lower: half the dirt at the foot.
    let lower = level(-0.5).expect("a mask");
    let foot = dirt_at(&models["models/box"], &lower, 0.0);
    assert!(foot.iter().all(|&d| d > 60 && d < 200), "{foot:?}");
    // Far below, the wall has no ground: no mask at all.
    assert_eq!(level(-5.0), None);
    // The same scene twice is the same bytes.
    assert_eq!(level(-0.5).unwrap(), lower);
}

/// A paint file that darkens the vertices `at` names by `dirt`.
fn painted(dir: &Path, file: &str, tmdl: &[u8], at: &str, dirt: u8) {
    let mesh = PaintMesh::from_tmdl(tmdl).unwrap();
    let mut paint = Paint::new(&mesh);
    let texel = Texel {
        value: dirt,
        cover: 255,
    };
    let condition = Where::parse(at).unwrap();
    assert!(fill(&mut paint, &mesh, Channel::Dirt, texel, Some(&condition)) > 0);
    std::fs::write(dir.join(format!("{file}.tpnt")), paint.write()).unwrap();
}

#[test]
fn two_painted_copies_are_one_mesh_and_two_masks() {
    let dir = project("copies");
    let models = models(&dir);
    painted(&dir, "paint/s/a", &models["models/box"], "y < 0.5", 200);
    painted(&dir, "paint/s/b", &models["models/box"], "y > 0.5", 100);
    let houses = format!(
        "{}{}{}",
        house("a", -4.0, r#"paint: Some("paint/s/a")"#),
        house("b", 0.0, r#"paint: Some("paint/s/b")"#),
        house("c", 4.0, r#"paint: Some("paint/s/a")"#),
    );
    let s = scene(0.0, &houses);
    let (resolved, made) = make(&dir, &s, &models, Target::Pc);
    assert!(made.problems.is_empty(), "{:?}", made.problems);
    // One mesh, the scene's own; two masks, `a` and `c` sharing one.
    assert!(made.models.is_empty());
    assert_eq!(made.blobs.len(), 2);
    let by_name = masks(&resolved, &made);
    assert_eq!(by_name["a"], by_name["c"]);
    assert_ne!(by_name["a"], by_name["b"]);
    let tmdl = &models["models/box"];
    assert!(dirt_at(tmdl, &by_name["a"], 0.0).iter().all(|&d| d == 200));
    assert!(dirt_at(tmdl, &by_name["a"], 2.0).iter().all(|&d| d == 0));
    assert!(dirt_at(tmdl, &by_name["b"], 2.0).iter().all(|&d| d == 100));
    assert_eq!(made.blobs[0].id, asset_id(&made.blobs[0].name));
    for blob in &made.blobs {
        let mask = MaskBlob::parse(&blob.bytes).unwrap();
        assert_eq!(mask.model.0, asset_id("models/box"));
    }

    // A console has no mask stream: two recoloured copies, their colours the
    // mask's over the model's.
    let (resolved, made) = make(&dir, &s, &models, Target::N64);
    assert!(made.problems.is_empty(), "{:?}", made.problems);
    assert!(made.blobs.is_empty());
    assert_eq!(made.models.len(), 2);
    assert!(made.models.iter().all(|m| m.kind == Kind::Paint));
    assert_eq!(made.models.iter().map(|m| m.from).sum::<u32>(), 3);
    let base = Mesh::from_tmdl(tmdl).unwrap();
    for m in &made.models {
        let copy = Mesh::from_tmdl(&m.tmdl).unwrap();
        assert_eq!(m.tmdl.len(), tmdl.len(), "only the colours differ");
        assert_ne!(copy.colors(), base.colors());
    }
    let mut applied = resolved;
    products::apply(&mut applied, &made);
    let drawn = |name: &str| {
        let item = applied.items.iter().find(|i| i.name == name).unwrap();
        item.model.as_ref().unwrap().0
    };
    assert_eq!(drawn("a"), drawn("c"));
    assert_ne!(drawn("a"), drawn("b"));
}

#[test]
fn a_platform_can_leave_its_instances_unpainted() {
    let dir = project("platform");
    let models = models(&dir);
    let extra = "auto_masks: [Ground(height: 1.0)], platforms: (n64: Some((masks: Some(false))))";
    let s = scene(0.0, &house("house", 0.0, extra));
    let (_, n64) = make(&dir, &s, &models, Target::N64);
    assert!(n64.models.is_empty() && n64.edits.is_empty(), "{n64:?}");
    let (_, n3ds) = make(&dir, &s, &models, Target::N3ds);
    assert_eq!(n3ds.models.len(), 1);
}

#[test]
fn a_changed_model_transfers_and_says_so() {
    let dir = project("changed");
    let mut models = models(&dir);
    painted(&dir, "paint/s/a", &models["models/box"], "y < 0.5", 200);
    let s = scene(0.0, &house("a", 0.0, r#"paint: Some("paint/s/a")"#));
    let (_, made) = make(&dir, &s, &models, Target::Pc);
    assert!(made.problems.is_empty(), "{:?}", made.problems);

    // The box grows: its painted corners are elsewhere.
    let taller = BOX.replace("(2.0, 2.0, 2.0)", "(2.0, 3.0, 2.0)");
    models.insert("models/box".into(), baked(&dir, "taller", &taller));
    let (_, made) = make(&dir, &s, &models, Target::N64);
    assert!(made.problems.is_empty(), "{:?}", made.problems);
    let decisions: Vec<&String> = (made.report.stages.iter())
        .flat_map(|s| &s.decisions)
        .collect();
    assert!(
        decisions.iter().any(|d| d.contains("paint carried over")),
        "{decisions:?}"
    );

    // Where nothing of the paint is left the PC's bake refuses, by name.
    let far = "(shape: Box(size: (2.0, 2.0, 2.0)), color: (200, 180, 160, 255), pivot: Center)";
    models.insert("models/box".into(), baked(&dir, "moved", far));
    let (_, made) = make(&dir, &s, &models, Target::Pc);
    assert_eq!(made.problems.len(), 1, "{:?}", made.problems);
    let message = &made.problems[0].message;
    assert!(
        message.starts_with("a: ") && message.contains("paint transfer"),
        "{message}"
    );
}

/// The TSCN the bake writes for `scene`, and its products.
fn tscn(
    dir: &Path,
    scene: &Scene,
    models: &BTreeMap<String, Vec<u8>>,
    target: Target,
) -> (Vec<u8>, Products) {
    std::fs::write(dir.join("s.scene.ron"), scene.to_ron()).unwrap();
    let lib = Library::default();
    let manifest = Manifest::load(&repo().join("assets/manifest.toml")).unwrap();
    let meshes = MapMeshes {
        models,
        project: dir,
    };
    let req = Request {
        scene: "s",
        target,
        lib: &lib,
        manifest: &manifest,
        meshes: &meshes,
        stages: Stages::ALL,
        cancel: None,
    };
    products::bake_scene(dir, "s.scene.ron", &req, None).unwrap()
}

#[test]
fn a_baked_scene_names_the_mask_of_each_painted_node() {
    let dir = project("tscn");
    let models = models(&dir);
    painted(&dir, "paint/s/b", &models["models/box"], "y < 0.5", 200);
    let houses = format!(
        "{}{}",
        house("a", -4.0, ""),
        house("b", 0.0, r#"paint: Some("paint/s/b")"#),
    );
    let s = scene(0.0, &houses);
    let (blob, made) = tscn(&dir, &s, &models, Target::Pc);
    let baked = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
    assert_eq!(baked.version(), TSCN_PAINT_VERSION);
    // The ground, `a`, then `b`.
    let mut record = 2u32.to_le_bytes().to_vec();
    record.extend_from_slice(&made.blobs[0].id.to_le_bytes());
    assert_eq!(baked.masks().concat(), record);
    assert_eq!(mask_of(baked.masks(), 2), Some(made.blobs[0].id));
    assert_eq!(mask_of(baked.masks(), 1), None);
    assert_eq!(baked.nodes().count(), 3);

    // Without paint the same scene is the bytes it was: no chunk, no new
    // version.
    let mut plain = s.clone();
    for e in &mut plain.entities {
        e.paint = None;
    }
    let (blob, made) = tscn(&dir, &plain, &models, Target::Pc);
    assert!(made.edits.is_empty());
    let lib = Library::default();
    let resolved = resolve_for(&plain, &lib, 0.0, Target::Pc);
    assert_eq!(blob, to_tscn_of(&plain, &resolved, &Default::default()).0);
}
