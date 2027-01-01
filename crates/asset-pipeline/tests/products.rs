//! The scene products' plumbing (issue #381): nothing changes for a scene
//! without the new fields, the edits keep what the props refer to, and the
//! key follows every input.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use trino_asset_pipeline::Manifest;
use trino_asset_pipeline::products::{
    self, Edit, GenModel, GenNode, Kind, MapMeshes, Products, Request, Stages,
};
use trino_core::{Mat34, ModelId, ModelParams, asset_id};
use trino_scene::bake::{Chunks, to_tscn_for, to_tscn_of};
use trino_scene::{
    Library, NodeProps, PropField, PropValue, Resolved, Scene, Target, codegen, resolve_for,
};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn manifest() -> Manifest {
    Manifest::load(&repo().join("assets/manifest.toml")).unwrap()
}

const SCENE: &str = r#"(version: 18, name: "s", entities: [
    (name: "a", model: Some((path: "models/a"))),
    (name: "b", static: true, model: Some((path: "models/b"))),
    (name: "c", model: Some((path: "models/c"))),
])"#;

fn request<'a>(
    manifest: &'a Manifest,
    lib: &'a Library,
    meshes: &'a MapMeshes<'a>,
    target: Target,
) -> Request<'a> {
    Request {
        scene: "s",
        target,
        lib,
        manifest,
        meshes,
        stages: Stages::ALL,
        cancel: None,
    }
}

#[test]
fn a_scene_without_products_bakes_the_same_bytes() {
    let root = repo();
    let mut lib = Library::load(&root);
    lib.model_bounds = trino_asset_pipeline::manifest_model_bounds(&root.join("assets"));
    let manifest = manifest();
    let models = BTreeMap::new();
    let meshes = MapMeshes {
        models: &models,
        project: &root,
    };
    let files = trino_asset_pipeline::scene_check::scene_files(&root);
    assert!(!files.is_empty());
    for file in files {
        let scene = Scene::load(&file).unwrap();
        for target in [Target::Pc, Target::N64] {
            let resolved = resolve_for(&scene, &lib, 0.0, target);
            assert!(!products::wanted(&resolved), "{}", file.display());
            let req = request(&manifest, &lib, &meshes, target);
            let made = products::generate(&resolved, &req);
            assert_eq!(made, Products::default());
            let mut applied = resolved.clone();
            products::apply(&mut applied, &made);
            assert_eq!(applied, resolved);
            let before = to_tscn_for(&scene, &lib, target);
            assert_eq!(to_tscn_of(&scene, &applied, &Chunks::default()), before);
            assert_eq!(
                codegen::to_rust_of(&scene, &lib, &applied, target),
                codegen::to_rust_for(&scene, &lib, target),
            );
        }
    }
}

/// A product of one node and one mesh, dropping item `drop`.
fn made(drop: u32) -> Products {
    let name = "scenes/s/gen/cluster-00000001".to_string();
    Products {
        models: vec![GenModel {
            id: ModelId(asset_id(&name)),
            name: name.clone(),
            kind: Kind::Cluster,
            tmdl: Vec::new(),
            hash: 0,
            groups: Vec::new(),
            tris: 0,
            from: 1,
        }],
        edits: vec![(drop, Edit::Drop)],
        nodes: vec![GenNode {
            name,
            matrix: Mat34::IDENTITY,
            model: 0,
            cell: trino_core::NO_CELL,
            material: None,
            params: ModelParams::DEFAULT,
            lod: Vec::new(),
            blob: None,
        }],
        ..Products::default()
    }
}

#[test]
fn apply_keeps_prop_indices() {
    let scene = Scene::from_ron(SCENE).unwrap();
    let lib = Library::default();
    let mut resolved: Resolved = resolve_for(&scene, &lib, 0.0, Target::Pc);
    let refers = |node: u32, to: u32| NodeProps {
        node,
        kind: "k".into(),
        enabled: true,
        fields: vec![PropField {
            key: "to".into(),
            value: PropValue::Entity(to),
        }],
    };
    // `a` refers to `c`, `c` to `a`, `b` (dropped) to `a`.
    resolved.props = vec![refers(0, 2), refers(1, 0), refers(2, 0)];
    products::apply(&mut resolved, &made(1));
    let names: Vec<&str> = resolved.items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, ["a", "c", "scenes/s/gen/cluster-00000001"]);
    assert_eq!(resolved.props, vec![refers(0, 1), refers(1, 0)]);
    let node = &resolved.items[2];
    assert!(node.owner.is_empty() && node.art.is_none());
    assert_eq!(
        node.model.as_ref().unwrap().1,
        "scenes/s/gen/cluster-00000001"
    );
}

#[test]
fn the_key_changes_with_each_input() {
    let manifest = manifest();
    let lib = Library::default();
    let root = repo();
    let models = BTreeMap::from([("models/b".to_string(), vec![1u8, 2, 3])]);
    let meshes = MapMeshes {
        models: &models,
        project: &root,
    };
    let key = |text: &str, target: Target, meshes: &MapMeshes| {
        let resolved = resolve_for(&Scene::from_ron(text).unwrap(), &lib, 0.0, target);
        products::key(&resolved, &request(&manifest, &lib, meshes, target))
    };
    let base = key(SCENE, Target::Pc, &meshes);
    assert_eq!(key(SCENE, Target::Pc, &meshes), base);
    assert_ne!(key(SCENE, Target::N64, &meshes), base);
    let moved = SCENE.replace(
        r#"(name: "b","#,
        r#"(name: "b", transform: (pos: (1.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),"#,
    );
    assert_ne!(key(&moved, Target::Pc, &meshes), base);
    let other = BTreeMap::from([("models/b".to_string(), vec![1u8, 2, 4])]);
    let other = MapMeshes {
        models: &other,
        project: &root,
    };
    assert_ne!(key(SCENE, Target::Pc, &other), base);
    let mut stages = request(&manifest, &lib, &meshes, Target::Pc);
    stages.stages = Stages::DECALS;
    let mut resolved = resolve_for(&Scene::from_ron(SCENE).unwrap(), &lib, 0.0, Target::Pc);
    assert_ne!(products::key(&resolved, &stages), base);
    // The maps a model is shaded by (issue #365), of the whole and by submesh.
    let request = request(&manifest, &lib, &meshes, Target::Pc);
    let map = trino_core::SpriteId::from_path("sprites/wall_n");
    let maps = trino_core::SurfaceMaps::new(map, trino_core::surface_set::NO_MAP);
    let set = Some(trino_core::Surface::of(maps));
    resolved.items[1].surface = set;
    let whole = products::key(&resolved, &request);
    resolved.items[1].surface = None;
    resolved.items[1].sets = vec![None, set];
    let by_submesh = products::key(&resolved, &request);
    assert_ne!(whole, base);
    assert_ne!(by_submesh, base);
    assert_ne!(whole, by_submesh);
}

#[test]
fn products_are_the_same_on_two_runs_and_thread_counts() {
    let manifest = manifest();
    let lib = Library::default();
    let root = repo();
    let models = BTreeMap::new();
    let meshes = MapMeshes {
        models: &models,
        project: &root,
    };
    let resolved = resolve_for(&Scene::from_ron(SCENE).unwrap(), &lib, 0.0, Target::Pc);
    assert!(products::wanted(&resolved));
    let req = request(&manifest, &lib, &meshes, Target::Pc);
    let first = products::generate(&resolved, &req);
    assert_eq!(products::generate(&resolved, &req), first);
    std::thread::scope(|s| {
        let runs: Vec<_> = (0..4)
            .map(|_| {
                s.spawn(|| {
                    let meshes = MapMeshes {
                        models: &models,
                        project: &root,
                    };
                    let req = request(&manifest, &lib, &meshes, Target::Pc);
                    products::generate(&resolved, &req)
                })
            })
            .collect();
        for run in runs {
            assert_eq!(run.join().unwrap(), first);
        }
    });
    // A stored side file gives back what it holds.
    let text = products::save_text(&first).unwrap();
    assert_eq!(products::load_saved(&text, &resolved).unwrap(), first);
}

const CRATE: &str = r#"(shape: Box(size: (1.0, 1.0, 1.0)), color: (200, 180, 90, 255))"#;

/// A project with one model and one scene that asks for a merge.
fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "assets/manifest.toml",
        "version = 1\n\n[models.crate]\nfile = \"crate.prim.ron\"\n\n\
         [scenes.yard]\nfile = \"scenes/yard.scene.ron\"\n",
    );
    write("assets/shared/crate.prim.ron", CRATE);
    write(
        "scenes/yard.scene.ron",
        r#"(version: 18, name: "yard", entities: [
            (name: "a", static: true, model: Some((path: "models/crate"))),
        ])"#,
    );
    dir
}

#[test]
fn a_bake_with_products_records_them_and_reuses_the_unit() {
    use trino_asset_pipeline::{Platform, bake_recorded, record::BakeMode};
    let dir = project();
    let assets = dir.path().join("assets");
    let out = dir.path().join("target/assets/pc");
    let bake = || bake_recorded(&assets, Platform::Pc, &out, 1, BakeMode::Changed).unwrap();
    let first = bake();
    let scene = first
        .entries
        .iter()
        .find(|e| e.logical == "scenes/yard")
        .unwrap();
    assert_eq!(scene.format, "TSCN");
    let side = out.join(format!("{:08x}.products", scene.id));
    assert!(side.is_file(), "the unit keeps what apply needs");
    let blob = std::fs::read(out.join(&scene.file)).unwrap();
    // The second bake reuses the unit and writes the same files.
    let second = bake();
    assert!(side.is_file(), "the sweep keeps it");
    assert_eq!(std::fs::read(out.join(&scene.file)).unwrap(), blob);
    assert!(second.entries.iter().all(|e| !e.changed));
}
