//! The scene products' plumbing (issue #381): nothing changes for a scene
//! without the new fields, the edits keep what the props refer to, and the
//! key follows every input.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use trino_asset_pipeline::Manifest;
use trino_asset_pipeline::products::{
    self, Edit, GenBlob, GenModel, GenNode, Kind, MapMeshes, Problem, Products, Request,
    StageReport, Stages, World,
};
use trino_core::physics::Aabb;
use trino_core::{HwTier, Mat34, ModelId, ModelParams, Vec3, asset_id, scene};
use trino_scene::bake::{Chunks, to_tscn_for, to_tscn_of};
use trino_scene::{
    Library, LodDraw, LodItem, NodeProps, PropField, PropValue, Resolved, Scene, Target, codegen,
    resolve_for,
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

fn fnv(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &x| {
        (h ^ x as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

/// What every node gained with painted masks (issue #372): compiled out on the
/// consoles, `None` where a baked scene names the mask.
const MASK_LINES: &str = "        #[cfg(not(any(target_os = \"none\", target_os = \"horizon\")))]\n        mask: None,\n";

/// What main (88fe6c0c), before issue #381, bakes of
/// `fixtures/products_main.scene.ron`: `(target, TSCN, exported Rust)`, FNV-1a.
/// (A format change of TSCN or of the export moves them on purpose: print the
/// new ones from the failure and say so.)
const MAIN_BAKES: [(Target, u64, u64); 6] = [
    (Target::Pc, 0x50bca575c05fe8af, 0xe5664673e0992bd3),
    (Target::N64, 0xc0910bab75b63edd, 0xb44855544c7c9831),
    (Target::N3ds, 0x3d828ddca1832fed, 0x634d63ef18c7e9da),
    (Target::Web, 0xf36cbeeffaae5da4, 0xf86f91d14dc32e6d),
    (Target::N64Expanded, 0xc0910bab75b63edd, 0x02b254e03904a7db),
    (Target::N3dsNew, 0x3d828ddca1832fed, 0x0e26e2c4a9458aaf),
];

#[test]
fn a_scene_without_products_bakes_the_same_bytes() {
    let scene = Scene::from_ron(include_str!("fixtures/products_main.scene.ron")).unwrap();
    let lib = Library::default();
    let manifest = manifest();
    let root = repo();
    let models = BTreeMap::new();
    let meshes = MapMeshes {
        models: &models,
        project: &root,
    };
    assert_eq!(MAIN_BAKES.map(|b| b.0), Target::EVERY);
    for (target, tscn, rust) in MAIN_BAKES {
        let resolved = resolve_for(&scene, &lib, 0.0, target);
        let made = products::generate(&resolved, &request(&manifest, &lib, &meshes, target));
        assert_eq!(made, Products::default());
        let mut applied = resolved;
        products::apply(&mut applied, &made);
        let baked = to_tscn_of(&scene, &applied, &Chunks::default());
        assert_eq!(fnv(&baked.0), tscn, "{target:?}: TSCN");
        assert_eq!(baked, to_tscn_for(&scene, &lib, target));
        let text = codegen::to_rust_of(&scene, &lib, &applied, target);
        let before = text.0.replace(MASK_LINES, "");
        assert_eq!(fnv(before.as_bytes()), rust, "{target:?}: exported Rust");
    }
}

/// None of the repository's scenes asks for products, but the self-test's
/// painted one and the `decals` step's (left out here).
#[test]
fn a_scene_without_the_fields_wants_no_products() {
    let root = repo();
    let lib = Library::load(&root);
    let files = trino_asset_pipeline::scene_check::scene_files(&root);
    assert!(!files.is_empty());
    for file in files {
        // (These have decals, and the street static pieces too.)
        let with = ["selftest-decals.scene.ron", "old-street.scene.ron"];
        if with.iter().any(|f| file.ends_with(f)) {
            continue;
        }
        let scene = Scene::load(&file).unwrap();
        let paints = file.ends_with("selftest-paint.scene.ron");
        for target in Target::EVERY {
            let resolved = resolve_for(&scene, &lib, 0.0, target);
            assert_eq!(products::wanted(&resolved), paints, "{}", file.display());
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
            model: Some(0),
            cell: trino_core::NO_CELL,
            material: None,
            params: ModelParams::DEFAULT,
            surface: None,
            lod: Vec::new(),
            blob: None,
            alpha_cutoff: None,
            root: None,
            authored: None,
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
fn the_key_follows_every_model_and_file_the_fields_name() {
    const NAMED: &str = r#"(version: 18, name: "s", entities: [
        (name: "a", static: true, model: Some((path: "models/a",
            lod: [(distance: 5.0, path: Some("models/far"))]))),
        (name: "b", static: true, proxy: Model("models/stand_in", 30.0)),
        (name: "c", foliage: Some((rules: "foliage/lawn", area: Mesh("models/hill")))),
    ])"#;
    const RULES: &str = r#"(species: [(model: "models/grass", per_m2: 6.0)])"#;
    let manifest = manifest();
    let lib = Library::default();
    let dir = tempfile::tempdir().unwrap();
    let rules = dir.path().join("assets/foliage/lawn.foliage.ron");
    std::fs::create_dir_all(rules.parent().unwrap()).unwrap();
    std::fs::write(&rules, RULES).unwrap();
    let scene = Scene::from_ron(NAMED).unwrap();
    let resolved = resolve_for(&scene, &lib, 0.0, Target::Pc);
    let mut models: BTreeMap<String, Vec<u8>> = ["a", "far", "stand_in", "hill", "grass"]
        .map(|n| (format!("models/{n}"), vec![1u8]))
        .into();
    let key = |models: &BTreeMap<String, Vec<u8>>, scene_name: &str| {
        let meshes = MapMeshes {
            models,
            project: dir.path(),
        };
        let mut req = request(&manifest, &lib, &meshes, Target::Pc);
        req.scene = scene_name;
        products::key(&resolved, &req)
    };
    let mut last = key(&models, "s");
    // A scene and its copy are named apart.
    assert_ne!(key(&models, "t"), last);
    // A LOD level's model, an authored proxy, the area and a species.
    for name in ["far", "stand_in", "hill", "grass"] {
        models.insert(format!("models/{name}"), vec![2]);
        let now = key(&models, "s");
        assert_ne!(now, last, "{name}");
        last = now;
    }
    std::fs::write(&rules, RULES.replace("6.0", "7.0")).unwrap();
    assert_ne!(key(&models, "s"), last, "the rules file");
}

#[test]
fn the_key_follows_what_an_item_is_drawn_as() {
    let manifest = manifest();
    let lib = Library::default();
    let root = repo();
    let models = BTreeMap::new();
    let meshes = MapMeshes {
        models: &models,
        project: &root,
    };
    let req = request(&manifest, &lib, &meshes, Target::Pc);
    let resolved = resolve_for(&Scene::from_ron(SCENE).unwrap(), &lib, 0.0, Target::Pc);
    let base = products::key(&resolved, &req);
    let changed = |change: &dyn Fn(&mut trino_scene::DrawItem)| {
        let mut other = resolved.clone();
        // (`b` is the static one.)
        change(&mut other.items[1]);
        products::key(&other, &req)
    };
    assert_ne!(changed(&|i| i.toon = Some(Default::default())), base);
    assert_ne!(changed(&|i| i.semantic = [7, 0, 0, 0]), base);
    let outline = trino_core::scene::NodeOutline {
        color: trino_core::Color::WHITE,
        center: trino_core::Vec3::ZERO,
        radius: 1.0,
        pixels: 2.0,
    };
    assert_ne!(changed(&|i| i.outline = Some(outline)), base);
}

/// A product with decals is named by its cell, and so is what it says: a
/// renamed cell makes them again.
#[test]
fn the_key_follows_a_cells_name_where_there_are_decals() {
    const CELLS: &str = r#"(version: 18, name: "s", entities: [
        (name: "hall", vis: Some(Cell(size: (1.0, 1.0, 1.0)))),
        (name: "mark", decal: Some((material: "materials/m", size: (1.0, 1.0, 1.0)))),
    ])"#;
    let (manifest, lib, root) = (manifest(), Library::default(), repo());
    let models = BTreeMap::new();
    let meshes = MapMeshes {
        models: &models,
        project: &root,
    };
    let key = |text: &str| {
        let resolved = resolve_for(&Scene::from_ron(text).unwrap(), &lib, 0.0, Target::Pc);
        products::key(&resolved, &request(&manifest, &lib, &meshes, Target::Pc))
    };
    assert_ne!(key(CELLS), key(&CELLS.replace("hall", "lobby")));
}

/// A generated node's levels are as `lod: Auto`'s of a model: nearer on a
/// screen with fewer lines, and never inside the object.
#[test]
fn a_generated_nodes_levels_follow_the_picture() {
    let scene = Scene::from_ron(SCENE).unwrap();
    let mut resolved = resolve_for(&scene, &Library::default(), 0.0, Target::Pc);
    let mut matrix = Mat34::IDENTITY;
    matrix.m[0][3] = 4.0;
    let bounds = ([-3.0, 0.0, -4.0], [3.0, 0.0, 4.0]);
    let mut p = made(0);
    p.nodes[0].matrix = matrix;
    p.nodes[0].lod = vec![
        GenNode::level(&matrix, &bounds, 0.02, 1.0, 0),
        (200.0, 0.0, None),
    ];
    products::apply(&mut resolved, &p);
    let lod = &resolved.items.last().unwrap().lod;
    // (A metre at one metre covers 1080 / (2 tan 30°) pixels.)
    assert!((lod[0].distance - 0.02 * 935.307).abs() < 1e-3, "{lod:?}");
    assert!((lod[0].reach - 5.0).abs() < 1e-4, "{lod:?}");
    assert_eq!((lod[1].distance, lod[1].reach), (200.0, 0.0));
    let start = |view| scene::lod_start(lod[0].distance, lod[0].reach, (1.0, view), false);
    let n64 = scene::lod_view(240.0, 60f32.to_radians());
    assert!((start(1.0) - 23.706).abs() < 0.01 && (start(n64) - 9.157).abs() < 0.01);
}

/// Every kind of edit, a node, a blob, a chunk and an impostor level.
#[test]
fn a_side_file_gives_back_every_part() {
    let scene = Scene::from_ron(SCENE).unwrap();
    let lib = Library::default();
    let mut resolved = resolve_for(&scene, &lib, 0.0, Target::Pc);
    let impostor = trino_core::Impostor {
        sprite: trino_core::SpriteId(1),
        views: 8,
        cols: 4,
        tile: 32,
        size: 2.0,
        center: trino_core::Vec3::ZERO,
    };
    let far = LodItem::at(9.0, LodDraw::Impostor("impostors/c".into(), impostor));
    resolved.items[2].lod = vec![far.clone()];
    let mut p = made(0);
    p.key = 7;
    p.blobs = vec![GenBlob {
        name: "scenes/s/gen/paint-00000002".into(),
        id: 2,
        format: "TPNM",
        bytes: Vec::new(),
        groups: vec!["level1".into()],
    }];
    let near = LodItem {
        distance: 4.0,
        reach: 1.5,
        draw: LodDraw::Model(ModelId(3), "models/near".into()),
    };
    let gone = LodItem::at(20.0, LodDraw::Cull);
    p.edits = vec![
        (0, Edit::Drop),
        (1, Edit::NoModel),
        (
            2,
            Edit::Model {
                model: 0,
                lod: vec![near, far, gone],
            },
        ),
        (3, Edit::Mask { blob: 0 }),
    ];
    p.nodes[0].blob = Some(0);
    p.nodes[0].lod = vec![(5.0, 1.5, Some(0)), (30.0, 0.0, None)];
    p.chunks.insert(*b"PNTM", vec![1, 2, 3]);
    p.report.stages = vec![StageReport {
        stage: "merge".into(),
        inputs: 2,
        decisions: vec!["one cluster".into()],
        ..StageReport::default()
    }];
    p.problems = vec![Problem {
        owner: vec![1, 2],
        message: "why".into(),
    }];
    let text = products::save_text(&p).unwrap();
    assert_eq!(products::load_saved(&text, &resolved).unwrap(), p);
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
    let unit = "gen:scenes/yard".to_string();
    assert!(first.rebaked.contains(&unit), "{:?}", first.rebaked);
    assert!(!second.rebaked.contains(&unit), "{:?}", second.rebaked);
}

/// A collider keeps its model's bounds where the platform hides the entity
/// and does not even bake the model (issue #381).
#[test]
fn a_bake_knows_the_bounds_of_a_model_its_platform_does_not_bake() {
    use trino_asset_pipeline::{Platform, bake_all};
    let dir = project();
    let write = |path: &str, text: &str| std::fs::write(dir.path().join(path), text).unwrap();
    write(
        "assets/manifest.toml",
        "version = 1\n\n[models.tile]\nfile = \"crate.prim.ron\"\nplatforms = [\"n64\"]\n\
         collision = \"visual\"\n\n[scenes.yard]\nfile = \"scenes/yard.scene.ron\"\n",
    );
    write(
        "scenes/yard.scene.ron",
        r#"(version: 18, name: "yard", entities: [
            (name: "auto", model: Some((path: "models/tile")), collider: Some(()),
             platforms: (pc: Some((visible: Some(false))))),
            (name: "mesh", model: Some((path: "models/tile")),
             collider: Some((shape: Mesh("models/tile"))),
             platforms: (pc: Some((visible: Some(false))))),
        ])"#,
    );
    let out = dir.path().join("target/assets/pc");
    bake_all(&dir.path().join("assets"), Platform::Pc, &out).unwrap();
}

/// A bake that keeps no record (a package's) leaves no side file in the folder.
#[test]
fn a_bake_without_a_record_writes_no_side_file() {
    use trino_asset_pipeline::{BakeOptions, Platform, bake_with_options};
    let dir = project();
    let out = dir.path().join("package/assets/pc");
    let opts = BakeOptions::for_pc_package("native", 1);
    let report = bake_with_options(&dir.path().join("assets"), Platform::Pc, &out, opts).unwrap();
    assert!(report.entries.iter().any(|e| e.logical == "scenes/yard"));
    for file in std::fs::read_dir(&out).unwrap() {
        let name = file.unwrap().file_name().into_string().unwrap();
        assert!(!name.ends_with(".products"), "{name}");
    }
}

#[test]
fn a_console_scene_has_one_blob_a_tier_only_where_they_differ() {
    use trino_asset_pipeline::{Platform, console_models};
    let dir = project();
    let assets = dir.path().join("assets");
    let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();
    let models = console_models::bake(&assets, &manifest, Platform::N64).unwrap();
    let bake = || {
        let decl = &manifest.scenes["yard"];
        products::console_scene(&assets, &manifest, decl, Platform::N64, &models).unwrap()
    };
    let one = bake();
    assert_eq!(one.tscn.len(), 1);
    assert_eq!(one.tscn[0].tier, None);
    assert!(one.files.is_empty());
    std::fs::write(
        dir.path().join("scenes/yard.scene.ron"),
        r#"(version: 18, name: "yard", entities: [
            (name: "a", static: true, model: Some((path: "models/crate")),
                platforms: (n64_expanded: Some((scale: Some((2.0, 2.0, 2.0)))))),
        ])"#,
    )
    .unwrap();
    let two = bake();
    let tiers: Vec<_> = two.tscn.iter().map(|t| t.tier).collect();
    assert_eq!(tiers, [Some(HwTier::Base), Some(HwTier::Expanded)]);
    assert_ne!(two.tscn[0].bytes, two.tscn[1].bytes);
    assert!(two.files.is_empty());
}

/// A mesh wider than the grid holds (a sea, a sky) is still found at its edges.
#[test]
fn the_world_finds_a_mesh_over_a_kilometre_wide() {
    use trino_asset_pipeline::{Platform, bake_model};
    let dir = tempfile::tempdir().unwrap();
    let prim = dir.path().join("sea.prim.ron");
    std::fs::write(
        &prim,
        CRATE.replace("(1.0, 1.0, 1.0)", "(3000.0, 1.0, 3000.0)"),
    )
    .unwrap();
    let manifest = manifest();
    let opts = manifest.models.values().next().unwrap();
    let mut plain = opts.options_for(Platform::Pc, "sea");
    plain.texture = None;
    plain.grading = None;
    plain.ao = None;
    let sea = bake_model(&prim, &plain).unwrap();
    let models = BTreeMap::from([("models/sea".to_string(), sea)]);
    let meshes = MapMeshes {
        models: &models,
        project: dir.path(),
    };
    let scene = Scene::from_ron(
        r#"(version: 18, name: "s", entities: [(name: "sea", model: Some((path: "models/sea")))])"#,
    )
    .unwrap();
    let resolved = resolve_for(&scene, &Library::default(), 0.0, Target::Pc);
    let world = World::new(&resolved, &meshes);
    let near = |x: f32| {
        let mut out = Vec::new();
        let at = Vec3::new(x, 0.0, x);
        world.in_box(&Aabb { min: at, max: at }, &mut out);
        out
    };
    assert_eq!(near(1400.0), [0]);
    assert_eq!(near(0.0), [0]);
    assert!(near(1600.0).is_empty());
    // A box past any cell number asks, and does not overflow.
    assert!(near(-1.0e30).is_empty());
}

/// A console's meshes are its own, baked when asked.
#[test]
fn a_platforms_meshes_come_from_its_own_masters() {
    use trino_asset_pipeline::products::{MeshSource, SourceMeshes};
    let dir = project();
    let assets = dir.path().join("assets");
    std::fs::create_dir_all(assets.join("n64")).unwrap();
    std::fs::write(
        assets.join("n64/crate.prim.ron"),
        CRATE.replace("(1.0, 1.0, 1.0)", "(2.0, 2.0, 2.0)"),
    )
    .unwrap();
    let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();
    let manifest = std::sync::Arc::new(manifest);
    let pc = SourceMeshes::new(&assets, Target::Pc, manifest.clone());
    let n64 = SourceMeshes::new(&assets, Target::N64, manifest);
    assert!(pc.hash("models/crate").is_some());
    assert_ne!(pc.hash("models/crate"), n64.hash("models/crate"));
    assert_ne!(pc.tmdl("models/crate"), n64.tmdl("models/crate"));
    assert_eq!(pc.tmdl("models/none"), None);
}

/// A model the manifest leaves out of a platform is not in its build, so no
/// stage may read it there; the tiers of a platform share their bakes.
#[test]
fn a_platforms_meshes_leave_out_what_its_build_does() {
    use trino_asset_pipeline::products::{MeshSource, SourceMeshes};
    let dir = project();
    let assets = dir.path().join("assets");
    let path = assets.join("manifest.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    let only = text.replace(
        "[models.crate]\n",
        "[models.crate]\nplatforms = [\"pc\", \"n64\"]\n",
    );
    assert_ne!(only, text);
    std::fs::write(&path, only).unwrap();
    let manifest = std::sync::Arc::new(Manifest::load(&path).unwrap());
    let pc = SourceMeshes::new(&assets, Target::Pc, manifest.clone());
    let n3ds = SourceMeshes::new(&assets, Target::N3ds, manifest.clone());
    let n64 = SourceMeshes::new(&assets, Target::N64, manifest);
    assert!(pc.tmdl("models/crate").is_some());
    assert_eq!(n3ds.tmdl("models/crate"), None);
    assert_eq!(n3ds.hash("models/crate"), None);
    assert_eq!(n3ds.baked_count(), 0);
    assert!(n64.tmdl("models/crate").is_some());
    let pak = n64.of(Target::N64Expanded);
    assert!(pak.shares(&n64));
    assert!(pak.tmdl("models/crate").is_some());
    assert_eq!(pak.baked_count(), 1);
}

/// A run cancelled while its key bakes the meshes asks for no more of them.
#[test]
fn a_cancelled_run_reads_no_more_models() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    struct Cancels<'a> {
        stop: &'a AtomicBool,
        asked: AtomicUsize,
    }
    impl products::MeshSource for Cancels<'_> {
        fn tmdl(&self, _: &str) -> Option<std::borrow::Cow<'_, [u8]>> {
            self.asked.fetch_add(1, Ordering::Relaxed);
            self.stop.store(true, Ordering::Relaxed);
            None
        }
        fn side(&self, _: &str) -> Option<std::borrow::Cow<'_, [u8]>> {
            None
        }
    }
    let lib = Library::default();
    let manifest = manifest();
    let scene = Scene::from_ron(
        r#"(version: 18, name: "s", entities: [
            (name: "mark", decal: Some((material: "materials/x", size: (1.0, 1.0, 1.0)))),
            (name: "a", static: true, model: Some((path: "models/a"))),
            (name: "b", static: true, model: Some((path: "models/b"))),
            (name: "c", static: true, model: Some((path: "models/c"))),
        ])"#,
    )
    .unwrap();
    let resolved = resolve_for(&scene, &lib, 0.0, Target::Pc);
    let stop = AtomicBool::new(false);
    let meshes = Cancels {
        stop: &stop,
        asked: AtomicUsize::new(0),
    };
    let req = Request {
        scene: "s",
        target: Target::Pc,
        lib: &lib,
        manifest: &manifest,
        meshes: &meshes,
        stages: Stages::ALL,
        cancel: Some(&stop),
    };
    assert_eq!(products::generate_or_stop(&resolved, &req), None);
    // (One model's hash and mesh.)
    assert_eq!(meshes.asked.load(Ordering::Relaxed), 1);
}

/// A blob format the side file could not read back is refused on the bake
/// that makes it, not on every one after.
#[test]
fn a_side_file_refuses_a_format_it_cannot_read_back() {
    let made = Products {
        blobs: vec![GenBlob {
            name: "scenes/s/gen/paint-00000000".into(),
            id: 1,
            format: "XXXX",
            bytes: vec![1],
            groups: Vec::new(),
        }],
        ..Products::default()
    };
    let said = products::save_text(&made).unwrap_err();
    assert_eq!(said, "products: no format `XXXX`");
}
