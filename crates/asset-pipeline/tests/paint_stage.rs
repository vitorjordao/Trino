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
use trino_core::paint::MaskBlob;
use trino_core::render3d::Mesh;
use trino_core::render3d::{Camera3, PcGpuReject};
use trino_core::scene::{BakedScene, TSCN_PAINT_VERSION, mask_of};
use trino_core::{DEFAULT_LIGHT, ModelId, Vec2, Vec3, asset_id};
use trino_scene::bake::to_tscn_of;
use trino_scene::budget::{FrameBudget, Painted, estimate_painted};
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

/// A wall on a plinth has no dirt at its foot unless the plinth is ground:
/// tagged or named so.
#[test]
fn only_ground_gives_ground_dirt() {
    let dir = project("plinth");
    let models = models(&dir);
    // The plinth's top is the wall's foot; the ground is far below.
    let stand = |name: &str, extra: &str| {
        let plinth = format!(
            r#"(name: "{name}", static: true, transform: (pos: (0.0, -1.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/slab")), {extra}),"#
        );
        let wall = house("house", 0.0, "auto_masks: [Ground(height: 1.0)]");
        let s = scene(-5.0, &format!("{plinth}{wall}"));
        let (resolved, made) = make(&dir, &s, &models, Target::Pc);
        assert!(made.problems.is_empty(), "{:?}", made.problems);
        masks(&resolved, &made).remove("house")
    };
    assert_eq!(stand("plinth", ""), None, "a plinth is no ground");
    for (name, extra) in [("plinth", r#"tags: ["ground"],"#), ("ground_2", "")] {
        let surf = stand(name, extra).expect("a mask");
        let foot = dirt_at(&models["models/box"], &surf, 0.0);
        assert!(foot.iter().all(|&d| d == 255), "{name} {extra}: {foot:?}");
    }
}

/// Occlusion rays: the side of a box that faces a near neighbour is darkened,
/// the side turned away is not.
#[test]
fn occlusion_darkens_what_a_neighbour_hides() {
    let dir = project("rays");
    let models = models(&dir);
    let auto = "auto_masks: [Occlusion(distance: 1.0)]";
    let boxes = format!("{}{}", house("house", 0.0, auto), house("wall", 2.25, ""));
    // The ground far below hides nothing.
    let (resolved, made) = make(&dir, &scene(-5.0, &boxes), &models, Target::Pc);
    assert!(made.problems.is_empty(), "{:?}", made.problems);
    let surf = masks(&resolved, &made).remove("house").expect("a mask");
    let mesh = PaintMesh::from_tmdl(&models["models/box"]).unwrap();
    let side = |x: f32| -> Vec<u8> {
        (mesh.positions.iter().zip(&mesh.normals).zip(&surf))
            .filter(|((_, n), _)| (n[0] - x).abs() < 0.1)
            .map(|(_, s)| s[Channel::Occlusion.byte()])
            .collect()
    };
    let (near, far) = (side(1.0), side(-1.0));
    assert!(!near.is_empty() && !far.is_empty());
    // (255 is open sky.)
    assert!(near.iter().all(|&o| o < 235), "{near:?}");
    assert!(far.iter().all(|&o| o == 255), "{far:?}");
}

/// Every automatic mask at once on one scene: the same bytes on every
/// machine.
#[test]
fn the_automatic_masks_are_the_same_everywhere() {
    let dir = project("hash");
    let models = models(&dir);
    let auto = "auto_masks: [Ground(height: 1.5), Occlusion(distance: 1.0), \
                Wet(below: 0.8), Moss(up: 0.7, north: 0.3)]";
    let boxes = format!("{}{}", house("house", 0.0, auto), house("wall", 2.25, ""));
    let (resolved, made) = make(&dir, &scene(-0.25, &boxes), &models, Target::Pc);
    assert!(made.problems.is_empty(), "{:?}", made.problems);
    let surf = masks(&resolved, &made).remove("house").expect("a mask");
    let hash = (surf.as_flattened().iter()).fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
        (h ^ b as u64).wrapping_mul(0x100_0000_01b3)
    });
    assert_eq!(hash, 7_368_508_989_157_668_457, "{surf:?}");
}

const FAR: &str = "(shape: Box(size: (2.0, 2.0, 2.0)), color: (90, 200, 220, 255), pivot: Bottom)";

#[test]
fn a_painted_instance_keeps_its_paint_at_a_level_of_detail() {
    let dir = project("levels");
    let mut models = models(&dir);
    models.insert("models/box_far".to_string(), baked(&dir, "box_far", FAR));
    let house = r#"(name: "house", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/box", lod: [(distance: 10.0, path: Some("models/box_far"))])), auto_masks: [Ground(height: 0.6)]),"#;
    let scene = scene(0.0, house);
    let far = asset_id("models/box_far");

    // The PC and the Web: one mask, over both meshes.
    let (resolved, made) = make(&dir, &scene, &models, Target::Pc);
    assert_eq!(made.problems, []);
    assert_eq!(resolved.items[1].lod.len(), 1);
    let mask = MaskBlob::parse(&made.blobs[0].bytes).unwrap();
    let meshes: Vec<_> = mask.meshes().collect();
    assert_eq!(meshes.len(), 2, "the model and its level");
    assert_eq!(meshes[1].0.0, far);
    for (model, surf) in [("models/box", meshes[0].1), ("models/box_far", meshes[1].1)] {
        let low = dirt_at(&models[model], surf, 0.0);
        let high = dirt_at(&models[model], surf, 2.0);
        assert!(low.iter().all(|&d| d > 0), "{model}: {low:?}");
        assert!(high.iter().all(|&d| d == 0), "{model}: {high:?}");
    }

    // The budget: near or far, the painted house is drawn on the CPU.
    let mut drawn = resolved.clone();
    let ids = products::apply_with_masks(&mut drawn, &made);
    let blob = |id: u32| {
        let mask = made.blobs.iter().find(|b| b.id == id);
        mask.map(|b| b.bytes.as_slice())
    };
    let painted = Painted {
        ids: &ids,
        blob: &blob,
    };
    let meshes = |id: ModelId| {
        let named = made.models.iter().find(|m| m.id == id);
        let baked = models.iter().find(|(name, _)| asset_id(name) == id.0);
        (named.map(|m| &m.tmdl[..])).or_else(|| baked.map(|(_, b)| &b[..]))
    };
    for z in [-6.0, -40.0] {
        let camera = Camera3 {
            eye: Vec3::new(0.0, 1.0, z),
            target: Vec3::new(0.0, 1.0, 0.0),
            ..Camera3::DEFAULT
        };
        let screen = Vec2::new(640.0, 480.0);
        let budget = |masks: Painted| {
            let light = DEFAULT_LIGHT;
            estimate_painted(&drawn, masks, &meshes, &camera, &light, screen, Target::Pc)
        };
        let of = |b: &FrameBudget| b.off_pc_gpu.iter().any(|r| r.0 == PcGpuReject::Painted);
        assert!(of(&budget(painted)), "at {z}");
        assert!(!of(&budget(Painted::NONE)), "at {z}");
    }

    // A console: a painted copy of the level too.
    let (mut resolved, made) = make(&dir, &scene, &models, Target::N64);
    assert_eq!(made.problems, []);
    assert_eq!(made.models.len(), 2);
    products::apply(&mut resolved, &made);
    let item = &resolved.items[1];
    let trino_scene::LodDraw::Model(id, name) = &item.lod[0].draw else {
        panic!("{:?}", item.lod[0]);
    };
    assert!(id.0 != far && name.contains("/gen/"), "{name}");
    let copy = made.models.iter().find(|m| m.id == *id).unwrap();
    assert!(copy.tmdl != models["models/box_far"]);
    assert_eq!(item.lod[0].distance, 10.0);
}

/// A doorway's card and a door's leaf are gone when the door is open: an
/// automatic mask beside them is the one of a wall alone (issue #377).
#[test]
fn auto_masks_take_no_door_for_a_wall() {
    let dir = project("doors");
    let models = models(&dir);
    let auto = "auto_masks: [Occlusion(distance: 1.0)]";
    let at = |name: &str, x: f32, extra: &str| {
        format!(
            r#"(name: "{name}", transform: (pos: ({x:?}, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), {extra}),"#
        )
    };
    let wall = house("house", 0.0, auto);
    let mask_beside = |beside: &str| {
        let s = scene(0.0, &format!("{wall}{beside}"));
        let (resolved, made) = make(&dir, &s, &models, Target::Pc);
        assert!(made.problems.is_empty(), "{:?}", made.problems);
        (masks(&resolved, &made).remove("house"), made.key)
    };
    let model = "model: Some((path: \"models/box\"))";
    let cells = [
        at(
            "street",
            0.0,
            "vis: Some(Cell(size: (40.0, 20.0, 40.0), exterior: true))",
        ),
        at("room", 30.0, "vis: Some(Cell(size: (4.0, 3.0, 4.0)))"),
    ]
    .concat();
    let doorway = |x: f32, stand_in: bool| {
        let portal = format!(
            "{model}, vis: Some(Portal(size: (2.0, 2.0, 0.1), a: \"street\", b: \"room\", open: false, stand_in: {stand_in}))"
        );
        at("door", x, &portal)
    };
    let alone = mask_beside(&cells).0;
    // (A box there does darken the wall.)
    let boxed = mask_beside(&format!("{cells}{}", at("crate", 2.05, model))).0;
    assert_ne!(boxed, alone);

    let card = mask_beside(&format!("{cells}{}", doorway(2.05, true))).0;
    assert_eq!(card, alone, "a stand-in card");
    // The leaf and what is on it, its door far off.
    let leaf = format!(
        "{model}, tags: [\"leaf:door\"], children: [{}]",
        at("handle", 0.0, model)
    );
    let leaf = mask_beside(&format!(
        "{cells}{}{}",
        doorway(20.0, true),
        at("leaf", 2.05, &leaf)
    ))
    .0;
    assert_eq!(leaf, alone, "a leaf");

    // The key follows: what was a wall until it became a stand-in.
    let open = mask_beside(&format!("{cells}{}", doorway(2.05, false)));
    let covered = mask_beside(&format!("{cells}{}", doorway(2.05, true)));
    assert_ne!(open.0, covered.0);
    assert_ne!(open.1, covered.1, "the products' key");
}
