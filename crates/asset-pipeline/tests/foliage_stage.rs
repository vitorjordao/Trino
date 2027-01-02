//! Issue #374: the foliage stage of the scene products.

use std::collections::BTreeMap;
use std::path::Path;

use trino_asset_pipeline::products::{self, MapMeshes, Products, Request, Stages};
use trino_asset_pipeline::{Manifest, MeshData, SubmeshData};
use trino_core::foliage::{FOLI_TAG, Foliage, foli_ids};
use trino_core::scene::{TSCN_FOLIAGE_VERSION, TscnView};
use trino_core::{Mesh, Vec3};
use trino_scene::bake::to_tscn_of;
use trino_scene::{Library, Resolved, Scene, Target, resolve_for};

/// A flat quad of `w` by `d` metres at height `y` of its own space.
fn quad(w: f32, d: f32, y: f32) -> Vec<u8> {
    let (x, z) = (w / 2.0, d / 2.0);
    MeshData {
        positions: vec![[-x, y, -z], [x, y, -z], [x, y, z], [-x, y, z]],
        normals: vec![[0.0, 1.0, 0.0]; 4],
        colors: vec![[200, 200, 200, 255]; 4],
        indices: vec![0, 2, 1, 0, 3, 2],
        ..MeshData::default()
    }
    .encode()
    .expect("quad")
}

/// Two crossed cards, 0.2 m wide and 0.4 m tall: four triangles.
fn tuft() -> Vec<u8> {
    MeshData {
        positions: vec![
            [-0.1, 0.0, 0.0],
            [0.1, 0.0, 0.0],
            [0.1, 0.4, 0.0],
            [-0.1, 0.4, 0.0],
            [0.0, 0.0, -0.1],
            [0.0, 0.0, 0.1],
            [0.0, 0.4, 0.1],
            [0.0, 0.4, -0.1],
        ],
        normals: vec![[0.0, 1.0, 0.0]; 8],
        colors: vec![[60, 140, 40, 255]; 8],
        indices: vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7],
        ..MeshData::default()
    }
    .encode()
    .expect("tuft")
}

const SCENE: &str = r#"(version: 18, name: "yard", entities: [
    (name: "ground", model: Some((path: "models/ground"))),
    (name: "road", tags: ["road"], transform: (pos: (0.0, 0.01, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/road"))),
    (name: "room", transform: (pos: (-6.0, 1.5, -6.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), vis: Some(Cell(size: (4.0, 3.0, 4.0)))),
    (name: "lawn", transform: (pos: (0.0, 1.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
        foliage: Some((rules: "foliage/lawn", area: Box((18.0, 4.0, 18.0))))),
])"#;

const RULES: &str = r#"(
    species: [(model: "models/tuft", per_m2: 3.0, scale: (0.8, 1.2))],
    keep_off: ["road"], margin: 0.15, seed: 3,
)"#;

/// A project holding the rules, and its meshes.
struct Yard {
    dir: tempfile::TempDir,
    models: BTreeMap<String, Vec<u8>>,
    manifest: Manifest,
}

impl Yard {
    fn new() -> Yard {
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let rules = dir.path().join("assets/foliage/lawn.foliage.ron");
        std::fs::create_dir_all(rules.parent().unwrap()).unwrap();
        std::fs::write(rules, RULES).unwrap();
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        Yard {
            dir,
            manifest: Manifest::load(&repo.join("assets/manifest.toml")).unwrap(),
            models: BTreeMap::from([
                ("models/ground".to_string(), quad(20.0, 20.0, 0.0)),
                ("models/road".to_string(), quad(2.0, 20.0, 0.0)),
                ("models/tuft".to_string(), tuft()),
            ]),
        }
    }

    fn make(&self, scene: &str, target: Target) -> (Resolved, Products) {
        let scene = Scene::from_ron(scene).expect("scene");
        let lib = Library::default();
        let resolved = resolve_for(&scene, &lib, 0.0, target);
        let meshes = MapMeshes {
            models: &self.models,
            project: self.dir.path(),
        };
        let made = products::generate(
            &resolved,
            &Request {
                scene: "yard",
                target,
                lib: &lib,
                manifest: &self.manifest,
                meshes: &meshes,
                stages: Stages::ALL,
                cancel: None,
            },
        );
        (resolved, made)
    }
}

/// Every plant of every blob.
fn plants(made: &Products) -> Vec<Vec3> {
    let mut out = Vec::new();
    for blob in made.blobs.iter().filter(|b| b.format == "TFOL") {
        let foliage = Foliage::parse(&blob.bytes).expect("TFOL");
        for patch in foliage.patches() {
            for run in patch.runs() {
                out.extend(run.plants().map(|p| p.pos));
            }
        }
    }
    out
}

fn fnv(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &x| {
        (h ^ x as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

#[test]
fn a_pc_area_becomes_one_blob_of_plants_off_the_road_and_out_of_the_room() {
    let yard = Yard::new();
    let (_, made) = yard.make(SCENE, Target::Pc);
    assert_eq!(made.problems, []);
    assert!(made.models.is_empty() && made.nodes.is_empty());
    assert_eq!(made.blobs.len(), 1);
    let blob = &made.blobs[0];
    // A baked scene names it, in a v26 blob.
    let source = Scene::from_ron(SCENE).expect("scene");
    let resolved = resolve_for(&source, &Library::default(), 0.0, Target::Pc);
    let (tscn, warnings) = to_tscn_of(&source, &resolved, &made.chunks);
    assert_eq!(warnings, Vec::<String>::new());
    let baked = TscnView::parse(&tscn).expect("TSCN");
    assert_eq!(u16::from_le_bytes([tscn[4], tscn[5]]), TSCN_FOLIAGE_VERSION);
    let ids: Vec<u32> = baked
        .chunk(FOLI_TAG)
        .and_then(foli_ids)
        .expect("FOLI")
        .collect();
    assert_eq!(ids, [blob.id]);
    assert!(
        blob.name.starts_with("scenes/yard/gen/foliage-"),
        "{}",
        blob.name
    );
    let all = plants(&made);
    // 18 m square less the road (2.3 m with its margin) and the room, at 3/m2.
    let open = 18.0 * 18.0 - 2.3 * 18.0 - 16.0;
    assert!(
        (all.len() as f32 / (open * 3.0) - 1.0).abs() < 0.1,
        "{} plants",
        all.len()
    );
    for p in &all {
        assert!(p.y.abs() < 0.02, "a plant off the ground: {p:?}");
        // (A blob keeps 16 bits across a patch: under a millimetre.)
        assert!(
            p.x.abs() <= 9.01 && p.z.abs() <= 9.01,
            "outside the area: {p:?}"
        );
        assert!(p.x.abs() >= 1.149, "on the road: {p:?}");
        let in_room = (-8.0..=-4.0).contains(&p.x) && (-8.0..=-4.0).contains(&p.z);
        assert!(!in_room, "in the room: {p:?}");
    }
    // The same bytes again, and the bytes themselves: a change of placement
    // moves this on purpose.
    let again = yard.make(SCENE, Target::Pc).1;
    assert_eq!(again.blobs[0].bytes, blob.bytes);
    assert_eq!(fnv(&blob.bytes), 0x0de1_d4f4_70ce_39a6, "the blob's hash");
    assert!(
        made.report
            .stages
            .iter()
            .any(|s| s.stage == "foliage" && s.decisions.iter().any(|d| d.starts_with("lawn: "))),
        "{:?}",
        made.report
    );
}

#[test]
fn a_console_merges_patches_under_its_triangle_ceiling() {
    let yard = Yard::new();
    // The base N64 grows nothing, and says so.
    let (_, made) = yard.make(SCENE, Target::N64);
    assert!(made.problems.is_empty() && made.models.is_empty() && made.blobs.is_empty());
    assert!(made.report.stages[0].decisions[0].contains("max_foliage_tris"));
    // The 3DS at full density is past its 3000 triangles.
    let (_, made) = yard.make(SCENE, Target::N3ds);
    assert!(
        made.problems
            .iter()
            .any(|p| p.message.contains("the most is 3000")),
        "{:?}",
        made.problems
    );
    // With the entity's 3DS density lowered it fits: a mesh and a node a patch.
    let lower = SCENE.replace(
        r#"(name: "lawn", "#,
        r#"(name: "lawn", platforms: (n3ds: Some((foliage: Some(0.2)))), "#,
    );
    let (resolved, made) = yard.make(&lower, Target::N3ds);
    assert_eq!(made.problems, []);
    assert!(made.blobs.is_empty());
    assert!(!made.models.is_empty() && made.nodes.len() == made.models.len());
    let tris: u32 = made.models.iter().map(|m| m.tris).sum();
    let from: u32 = made.models.iter().map(|m| m.from).sum();
    assert_eq!(tris, from * 4);
    assert!((1..=3000).contains(&tris), "{tris}");
    // Each node draws inside its own 8 m patch, on the ground.
    for (node, model) in made.nodes.iter().zip(
        made.nodes
            .iter()
            .filter_map(|n| Some(&made.models[n.model?])),
    ) {
        let mesh = Mesh::from_tmdl(&model.tmdl).expect("TMDL");
        let centre = node.matrix.transform_point(Vec3::ZERO);
        for i in 0..mesh.vertex_count {
            let p = node.matrix.transform_point(mesh.position(i));
            assert!(
                (p.x - centre.x).abs() < 4.3 && (p.z - centre.z).abs() < 4.3,
                "{p:?}"
            );
            assert!((-0.01..0.6).contains(&p.y), "{p:?}");
        }
    }
    // Applied, the nodes follow the items.
    let items = resolved.items.len();
    let mut applied = resolved;
    products::apply(&mut applied, &made);
    assert_eq!(applied.items.len(), items + made.nodes.len());
}

#[test]
fn a_missing_mesh_and_a_missing_rules_file_are_problems() {
    let mut yard = Yard::new();
    let named = SCENE.replace("foliage/lawn", "foliage/none");
    let (_, made) = yard.make(&named, Target::Pc);
    assert!(
        made.problems[0].message.contains("none.foliage.ron"),
        "{:?}",
        made.problems
    );
    yard.models.remove("models/tuft");
    let (_, made) = yard.make(SCENE, Target::Pc);
    assert!(
        made.problems[0].message.contains("models/tuft"),
        "{:?}",
        made.problems
    );
    assert!(made.blobs.is_empty());
}

/// [`quad`] leaning: `y = k * x`.
fn slope(w: f32, d: f32, k: f32) -> Vec<u8> {
    let (x, z) = (w / 2.0, d / 2.0);
    let len = (1.0 + k * k).sqrt();
    MeshData {
        positions: vec![
            [-x, -k * x, -z],
            [x, k * x, -z],
            [x, k * x, z],
            [-x, -k * x, z],
        ],
        normals: vec![[-k / len, 1.0 / len, 0.0]; 4],
        colors: vec![[200, 200, 200, 255]; 4],
        indices: vec![0, 2, 1, 0, 3, 2],
        ..MeshData::default()
    }
    .encode()
    .expect("slope")
}

/// A closed box of `w` by `h` by `d` metres standing on its origin.
fn house(w: f32, h: f32, d: f32) -> Vec<u8> {
    let (x, z) = (w / 2.0, d / 2.0);
    let positions = (0..8)
        .map(|i| {
            [
                if i & 1 == 0 { -x } else { x },
                if i & 2 == 0 { 0.0 } else { h },
                if i & 4 == 0 { -z } else { z },
            ]
        })
        .collect();
    let faces: [[u32; 4]; 6] = [
        [0, 1, 3, 2],
        [4, 6, 7, 5],
        [0, 4, 5, 1],
        [2, 3, 7, 6],
        [0, 2, 6, 4],
        [1, 5, 7, 3],
    ];
    MeshData {
        positions,
        normals: vec![[0.0, 1.0, 0.0]; 8],
        colors: vec![[180, 160, 140, 255]; 8],
        indices: faces
            .iter()
            .flat_map(|[a, b, c, d]| [*a, *b, *c, *a, *c, *d])
            .collect(),
        ..MeshData::default()
    }
    .encode()
    .expect("house")
}

/// A street on a slope with a house, and enough lawn for ten thousand plants.
#[test]
fn a_street_on_a_slope_grows_ten_thousand_plants_around_its_house() {
    let mut yard = Yard::new();
    let rules = yard.dir.path().join("assets/foliage/lawn.foliage.ron");
    std::fs::write(rules, RULES.replace(r#"["road"]"#, r#"["road", "wall"]"#)).unwrap();
    yard.models.extend([
        ("models/hill".to_string(), slope(60.0, 60.0, 0.1)),
        ("models/street".to_string(), slope(4.0, 60.0, 0.1)),
        ("models/house".to_string(), house(6.0, 3.0, 8.0)),
    ]);
    let scene = r#"(version: 18, name: "street", entities: [
        (name: "hill", model: Some((path: "models/hill"))),
        (name: "street", tags: ["road"], transform: (pos: (0.0, 0.01, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/street"))),
        (name: "house", tags: ["wall"], transform: (pos: (10.0, 0.7, 10.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/house"))),
        (name: "verge", foliage: Some((rules: "foliage/lawn", area: Box((56.0, 20.0, 56.0)), density: 1.5))),
    ])"#;
    let (_, made) = yard.make(scene, Target::Pc);
    assert_eq!(made.problems, []);
    let all = plants(&made);
    assert!(all.len() >= 10_000, "{}", all.len());
    for p in &all {
        assert!((p.y - 0.1 * p.x).abs() < 0.03, "off the slope: {p:?}");
        assert!(p.x.abs() >= 2.149, "on the road: {p:?}");
        assert!(
            (p.x - 10.0).abs() > 3.0 || (p.z - 10.0).abs() > 4.0,
            "in the house: {p:?}"
        );
    }
}

#[test]
fn a_model_the_manifest_keeps_off_a_console_is_not_planted_there() {
    let mut yard = Yard::new();
    // The engine's grass is PC only; the yard's tuft takes its declaration.
    let grass = yard.manifest.models.remove("foliage_grass").unwrap();
    yard.manifest.models.insert("tuft".into(), grass);
    let (_, made) = yard.make(SCENE, Target::N3ds);
    assert_eq!(made.problems, []);
    assert!(made.models.is_empty() && made.nodes.is_empty() && made.blobs.is_empty());
    let (_, made) = yard.make(SCENE, Target::Pc);
    assert_eq!(made.blobs.len(), 1);
}

/// A project on disk whose lawn a room, a collider and a layer name can reach.
fn project(room_at: f32) -> tempfile::TempDir {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let write = |path: &str, text: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "assets/manifest.toml",
        "version = 1\n\n[models.ground]\nfile = \"ground.prim.ron\"\n\n\
         [models.tuft]\nfile = \"tuft.prim.ron\"\n\n\
         [scenes.yard]\nfile = \"scenes/yard.scene.ron\"\n",
    );
    write(
        "assets/shared/ground.prim.ron",
        "(shape: Plane(size: (20.0, 20.0)), color: (90, 90, 90, 255))",
    );
    write(
        "assets/shared/tuft.prim.ron",
        "(shape: Box(size: (0.2, 0.4, 0.2)), color: (60, 140, 40, 255))",
    );
    write(
        "assets/foliage/lawn.foliage.ron",
        r#"(species: [(model: "models/tuft", per_m2: 3.0)], seed: 3)"#,
    );
    write("scenes/yard.scene.ron", &yard_with_room(room_at));
    dir
}

fn yard_with_room(room_at: f32) -> String {
    format!(
        r#"(version: 18, name: "yard", entities: [
        (name: "ground", model: Some((path: "models/ground"))),
        (name: "room", transform: (pos: ({room_at}, 1.5, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), vis: Some(Cell(size: (6.0, 3.0, 6.0)))),
        (name: "lawn", transform: (pos: (0.0, 1.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            foliage: Some((rules: "foliage/lawn", area: Box((12.0, 4.0, 12.0))))),
    ])"#
    )
}

/// A bake, a room moved over the lawn, a bake again: the plants follow.
#[test]
fn a_room_moved_over_a_lawn_is_baked_again() {
    use trino_asset_pipeline::{Platform, bake_recorded, record::BakeMode};
    let dir = project(-40.0);
    let assets = dir.path().join("assets");
    let out = dir.path().join("target/assets/pc");
    let bake = || {
        let report = bake_recorded(&assets, Platform::Pc, &out, 1, BakeMode::Changed).unwrap();
        let blob = report.entries.iter().find(|e| e.format == "TFOL").unwrap();
        std::fs::read(out.join(&blob.file)).unwrap()
    };
    let under_the_room = |bytes: &[u8]| {
        let foliage = Foliage::parse(bytes).unwrap();
        let mut n = 0;
        for patch in foliage.patches() {
            for run in patch.runs() {
                n += run
                    .plants()
                    .filter(|p| p.pos.x.abs() < 3.0 && p.pos.z.abs() < 3.0)
                    .count();
            }
        }
        n
    };
    let open = bake();
    assert!(under_the_room(&open) > 50, "{}", under_the_room(&open));
    std::fs::write(
        dir.path().join("scenes/yard.scene.ron"),
        yard_with_room(0.0),
    )
    .unwrap();
    assert_eq!(under_the_room(&bake()), 0, "grass stands in the room");
}

/// Whatever the scatter reads is in the products' key.
#[test]
fn the_key_holds_everything_the_scatter_reads() {
    let yard = Yard::new();
    let key = |scene: &str, lib: &Library, manifest: &Manifest| {
        let scene = Scene::from_ron(scene).expect("scene");
        let resolved = resolve_for(&scene, lib, 0.0, Target::Pc);
        let meshes = MapMeshes {
            models: &yard.models,
            project: yard.dir.path(),
        };
        products::key(
            &resolved,
            &Request {
                scene: "yard",
                target: Target::Pc,
                lib,
                manifest,
                meshes: &meshes,
                stages: Stages::ALL,
                cancel: None,
            },
        )
    };
    let lib = Library::default();
    let scene = |extra: &str| SCENE.replace("])", &format!("    {extra}\n])"));
    let base = key(SCENE, &lib, &yard.manifest);
    // A room.
    let moved = SCENE.replace("pos: (-6.0, 1.5, -6.0)", "pos: (0.0, 1.5, 0.0)");
    assert_ne!(key(&moved, &lib, &yard.manifest), base, "a room moved");
    // A collider with no model that the rules keep off.
    let fence = |x: f32| {
        scene(&format!(
            r#"(name: "fence", transform: (pos: ({x:?}, 0.5, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), tags: ["road"], collider: Some((shape: Box(size: (1.0, 1.0, 1.0))))),"#
        ))
    };
    assert_ne!(
        key(&fence(2.0), &lib, &yard.manifest),
        key(&fence(3.0), &lib, &yard.manifest),
        "a collider moved"
    );
    // The names of the collision layers.
    let mut named = Library::default();
    named.physics.layers.push("hedge".to_string());
    assert_ne!(key(SCENE, &named, &yard.manifest), base, "a layer name");
    // What the manifest bakes a species for.
    let mut kept = Yard::new().manifest;
    let mut decl = kept.models["foliage_grass"].clone();
    decl.platforms = None;
    kept.models.insert("tuft".to_string(), decl.clone());
    let everywhere = key(SCENE, &lib, &kept);
    decl.platforms = Some(vec!["n64".to_string()]);
    kept.models.insert("tuft".to_string(), decl);
    assert_ne!(
        key(SCENE, &lib, &kept),
        everywhere,
        "the manifest's platforms"
    );
}

/// A game loads a scene's groups: the species' models are part of what the
/// scene draws, so `assets check` says when their group is not loaded.
#[test]
fn a_species_group_the_scene_does_not_load_is_a_problem() {
    use trino_asset_pipeline::groups::scene_problems;
    let dir = project(-40.0);
    let manifest = "version = 1\n\n[groups.plants]\n\n[models.ground]\nfile = \"ground.prim.ron\"\n\n\
                    [models.tuft]\nfile = \"tuft.prim.ron\"\ngroups = [\"plants\"]\n";
    std::fs::write(dir.path().join("assets/manifest.toml"), manifest).unwrap();
    let manifest = Manifest::load(&dir.path().join("assets/manifest.toml")).unwrap();
    let lib = Library::load(dir.path());
    let scene = Scene::from_ron(&yard_with_room(-40.0)).unwrap();
    let said = scene_problems(&scene, &lib, &manifest);
    assert!(
        said.len() == 1 && said[0].contains("draws `models/tuft`"),
        "{said:?}"
    );
    let loads = yard_with_room(-40.0).replace(
        r#"name: "yard","#,
        r#"name: "yard", requires: ["boot", "plants"],"#,
    );
    let scene = Scene::from_ron(&loads).unwrap();
    assert_eq!(
        scene_problems(&scene, &lib, &manifest),
        Vec::<String>::new()
    );
}

/// Issue #374: a lawn that is a mesh runs under what stands on it. Under a
/// porch floor (no tag, no room) nothing grows through; under a high roof it
/// still does.
#[test]
fn a_mesh_lawn_does_not_grow_through_a_floor_over_it() {
    let mut yard = Yard::new();
    yard.models
        .insert("models/porch".to_string(), quad(4.0, 4.0, 0.0));
    let scene = r#"(version: 18, name: "yard", entities: [
        (name: "porch", transform: (pos: (-4.0, 0.15, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/porch"))),
        (name: "roof", transform: (pos: (4.0, 3.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/porch"))),
        (name: "lawn", foliage: Some((rules: "foliage/lawn", area: Mesh("models/ground")))),
    ])"#;
    let (_, made) = yard.make(scene, Target::Pc);
    assert_eq!(made.problems, vec![]);
    let all = plants(&made);
    let within = |cx: f32, p: &&Vec3| (p.x - cx).abs() < 1.9 && p.z.abs() < 1.9;
    let through = all.iter().filter(|p| p.y < 0.1 && within(-4.0, p)).count();
    assert_eq!(through, 0, "through the porch's floor");
    let under_roof = all.iter().filter(|p| p.y < 0.1 && within(4.0, p)).count();
    assert!(under_roof > 20, "{under_roof} under the roof");
}

/// A console's merged patches have no texture: a textured species is a
/// problem there, said by name, and stays planted on the PC.
#[test]
fn a_textured_species_is_refused_on_a_console() {
    let mut yard = Yard::new();
    let mut textured = MeshData::from_tmdl(&tuft()).expect("tuft");
    textured.uvs = vec![[0.0, 0.0]; textured.positions.len()];
    textured.texture = Some(7);
    yard.models
        .insert("models/tuft".to_string(), textured.encode().expect("tuft"));
    let (_, made) = yard.make(SCENE, Target::N3ds);
    let said: Vec<&str> = made.problems.iter().map(|p| p.message.as_str()).collect();
    assert!(
        said.len() == 1 && said[0].contains("`models/tuft` is textured"),
        "{said:?}"
    );
    assert!(made.models.is_empty(), "nothing merged without its texture");
    let (_, made) = yard.make(SCENE, Target::Pc);
    assert_eq!(made.problems, vec![]);
    assert!(!plants(&made).is_empty());
}

/// A model textured submesh by submesh has no default texture.
#[test]
fn a_species_textured_by_submesh_is_refused_on_a_console() {
    let mut yard = Yard::new();
    let mut textured = MeshData::from_tmdl(&tuft()).expect("tuft");
    textured.uvs = vec![[0.0, 0.0]; textured.positions.len()];
    textured.submeshes = vec![
        SubmeshData {
            first_index: 0,
            index_count: 6,
            texture: None,
            material: 0,
            name: None,
        },
        SubmeshData {
            first_index: 6,
            index_count: 6,
            texture: Some(7),
            material: 1,
            name: None,
        },
    ];
    yard.models
        .insert("models/tuft".to_string(), textured.encode().expect("tuft"));
    let (_, made) = yard.make(SCENE, Target::N3ds);
    assert!(
        made.problems
            .iter()
            .any(|p| p.message.contains("is textured")),
        "{:?}",
        made.problems
    );
}

/// A `keep_off` name nothing in the scene has is said, not ignored.
#[test]
fn a_keep_off_name_that_matches_nothing_is_reported() {
    let yard = Yard::new();
    let rules = yard.dir.path().join("assets/foliage/lawn.foliage.ron");
    std::fs::write(rules, RULES.replace(r#"["road"]"#, r#"["road", "wall"]"#)).unwrap();
    let (_, made) = yard.make(SCENE, Target::Pc);
    let said: Vec<&String> = made
        .report
        .stages
        .iter()
        .flat_map(|s| &s.decisions)
        .filter(|d| d.contains("keep_off"))
        .collect();
    assert!(said.len() == 1 && said[0].contains("`wall`"), "{said:?}");
}

/// A lawn under the street's own cell grows (#377: the exterior is outdoors),
/// one under a room is refused; the consoles' patches are the exterior's.
#[test]
fn a_lawn_of_the_exterior_cell_grows_and_its_patches_are_in_it() {
    let yard = Yard::new();
    let scene = r#"(version: 18, name: "yard", entities: [
        (name: "room", transform: (pos: (-6.0, 1.5, -6.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), vis: Some(Cell(size: (4.0, 3.0, 4.0)))),
        (name: "street", vis: Some(Cell(size: (40.0, 20.0, 40.0), exterior: true)), children: [
            (name: "ground", model: Some((path: "models/ground"))),
            (name: "road", tags: ["road"], model: Some((path: "models/road"))),
            (name: "lawn", transform: (pos: (0.0, 1.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
                foliage: Some((rules: "foliage/lawn", area: Box((10.0, 4.0, 10.0))))),
        ]),
    ])"#;
    let (resolved, made) = yard.make(scene, Target::N3ds);
    assert_eq!(resolved.warnings, Vec::<String>::new());
    assert_eq!(made.problems, []);
    let exterior = resolved.exterior_cell().expect("an exterior");
    assert!(!made.nodes.is_empty());
    assert!(made.nodes.iter().all(|n| n.cell == exterior));
    assert!(resolved.plants_seen(1 << exterior));
    assert!(!resolved.plants_seen(!(1 << exterior)));
    let inside = scene.replace(
        "vis: Some(Cell(size: (4.0, 3.0, 4.0)))",
        r#"vis: Some(Cell(size: (4.0, 3.0, 4.0))), children: [(name: "pot", foliage: Some((rules: "foliage/lawn", area: Box((1.0, 1.0, 1.0)))))]"#,
    );
    let (resolved, _) = yard.make(&inside, Target::Pc);
    assert!(
        resolved
            .warnings
            .iter()
            .any(|w| w.contains("interior cell")),
        "{:?}",
        resolved.warnings
    );
}

/// `keep_off` tags reach what is inside the tagged entity, and a door's leaf
/// is never ground.
#[test]
fn plants_keep_off_a_tagged_entitys_children_and_never_stand_on_a_leaf() {
    let mut yard = Yard::new();
    yard.models
        .insert("models/top".to_string(), quad(4.0, 4.0, 0.0));
    let scene = r#"(version: 18, name: "yard", entities: [
        (name: "ground", model: Some((path: "models/ground"))),
        (name: "wall", tags: ["road"], children: [
            (name: "stone", transform: (pos: (5.0, 0.01, 5.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/top"))),
        ]),
        (name: "gate", tags: ["leaf:front"], transform: (pos: (-5.0, 1.0, 5.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/top"))),
        (name: "lawn", transform: (pos: (0.0, 1.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            foliage: Some((rules: "foliage/lawn", area: Box((18.0, 4.0, 18.0))))),
    ])"#;
    let (_, made) = yard.make(scene, Target::Pc);
    assert_eq!(made.problems, []);
    let all = plants(&made);
    let over = |x: f32, z: f32| {
        all.iter()
            .filter(|p| (p.x - x).abs() < 1.9 && (p.z - z).abs() < 1.9)
            .collect::<Vec<_>>()
    };
    assert!(
        over(5.0, 5.0).is_empty(),
        "{} on the wall",
        over(5.0, 5.0).len()
    );
    let under_gate = over(-5.0, 5.0);
    assert!(
        !under_gate.is_empty() && under_gate.iter().all(|p| p.y < 0.5),
        "the ground under the gate, not its top: {under_gate:?}"
    );
}

/// The yard's scene with the lawn painted by hand.
fn hand_painted(seed: Option<u32>, road_x: f32) -> String {
    let seed = seed.map_or(String::new(), |s| format!("seed: Some({s}), "));
    SCENE
        .replace(
            "area: Box((18.0, 4.0, 18.0))",
            &format!("area: Box((18.0, 4.0, 18.0)), {seed}paint: Some(\"paint/yard/lawn\")"),
        )
        .replace(
            "pos: (0.0, 0.01, 0.0)",
            &format!("pos: ({road_x:?}, 0.01, 0.0)"),
        )
}

#[test]
fn what_was_painted_by_hand_outlasts_a_new_scatter() {
    use trino_asset_pipeline::paint::Tool;
    use trino_asset_pipeline::plant_paint::{PlantPaint, PlantStroke, pick_plant};

    let yard = Yard::new();
    let (_, plain) = yard.make(SCENE, Target::Pc);
    let all = plants(&plain);
    // Bare a disc, and take out the plant nearest (5, 5).
    let bare = Vec3::new(-4.0, 0.0, 3.0);
    let mut paint = PlantPaint::default();
    PlantStroke::new(&paint, Tool::Paint, 0).dab(&mut paint, bare, 2.0, 0.0, 1.0);
    let (taken, r) = pick_plant(&all, 5.0, 5.0, 2.0).expect("a plant there");
    // (The lawn stands 1 m up: its paint is in its own units.)
    assert!(paint.take(taken - Vec3::new(0.0, 1.0, 0.0), r));
    let file = yard.dir.path().join("paint/yard/lawn.plants.ron");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, paint.write()).unwrap();

    let far = |p: &Vec3, q: Vec3| (p.x - q.x).hypot(p.z - q.z);
    for (seed, road) in [(None, 0.0), (Some(77), 0.0), (None, 3.0)] {
        let (_, made) = yard.make(&hand_painted(seed, road), Target::Pc);
        assert!(made.problems.is_empty(), "{:?}", made.problems);
        let now = plants(&made);
        assert!(now.iter().all(|p| far(p, bare) > 1.6), "{seed:?} {road}");
        assert!(now.iter().all(|p| far(p, taken) > r), "{seed:?} {road}");
        assert!(now.len() * 10 > all.len() * 8, "the rest grows");
    }
    // Unmoved, the paint takes plants away and moves none.
    let (_, made) = yard.make(&hand_painted(None, 0.0), Target::Pc);
    let now = plants(&made);
    let kept: Vec<Vec3> = all
        .iter()
        .filter(|p| far(p, bare) > 2.4 && far(p, taken) > r)
        .copied()
        .collect();
    assert!(kept.iter().all(|p| now.contains(p)));
    assert!(now.iter().all(|p| all.contains(p)));
    // Without the file the scene says so.
    std::fs::remove_file(&file).unwrap();
    let (_, made) = yard.make(&hand_painted(None, 0.0), Target::Pc);
    assert!(
        made.problems
            .iter()
            .any(|p| p.message.contains("lawn.plants.ron")),
        "{:?}",
        made.problems
    );
}

/// Counts the instances of plants sent to it.
struct Sent {
    caps: trino_core::Caps,
    plants: u32,
}

impl trino_core::Renderer for Sent {
    fn caps(&self) -> &trino_core::Caps {
        &self.caps
    }
    fn begin_frame(&mut self, _: trino_core::Color) {}
    fn draw_sprite(
        &mut self,
        _: trino_core::SpriteId,
        _: trino_core::Vec2,
        _: &trino_core::SpriteParams,
    ) {
    }
    fn draw_model(
        &mut self,
        _: trino_core::ModelId,
        _: &trino_core::Transform3,
        _: trino_core::Material,
        _: &trino_core::ModelParams,
    ) {
    }
    fn draw_model_matrix(
        &mut self,
        _: trino_core::ModelId,
        _: &trino_core::Mat34,
        _: trino_core::Material,
        _: &trino_core::ModelParams,
    ) {
        self.plants += 1;
    }
    fn end_frame(&mut self) {}
}

#[test]
fn a_game_draws_a_baked_scenes_plants_with_the_exteriors_cell() {
    use trino_core::foliage::FoliageView;
    let scene = SCENE.replace(
        "(name: \"ground\"",
        "(name: \"outdoors\", vis: Some(Cell(size: (40.0, 10.0, 40.0), exterior: true))),\n    \
         (name: \"ground\"",
    );
    let yard = Yard::new();
    let (resolved, made) = yard.make(&scene, Target::Pc);
    let source = Scene::from_ron(&scene).expect("scene");
    let (tscn, _) = to_tscn_of(&source, &resolved, &made.chunks);
    let baked = trino_core::BakedScene::parse(Box::leak(tscn.into_boxed_slice())).expect("TSCN");
    let exterior = resolved.exterior_cell().expect("the outdoors");
    let blob = &made.blobs[0];
    let draw = |visible: u64| {
        let mut sent = Sent {
            caps: trino_core::Caps::PC,
            plants: 0,
        };
        let view = FoliageView::new(Vec3::new(0.0, 2.0, 0.0));
        let n = baked.draw_plants(&mut sent, &view, visible, |id| {
            (id.0 == blob.id).then_some(&blob.bytes[..])
        });
        assert_eq!(n, sent.plants);
        n
    };
    assert!(draw(u64::MAX) > 100);
    assert!(draw(1 << exterior) > 100);
    assert_eq!(draw(!(1 << exterior)), 0, "indoors, no plant is drawn");
}
