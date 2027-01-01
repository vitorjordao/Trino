//! Authored scene → `TSCN` → `BakedScene` → `draw_nodes`, with the real
//! meshes the manifest bakes: the repo's showcase and interior scenes, as a
//! game loads them at runtime, drawn through a counting renderer that runs
//! the engine's software T&L on every draw.

use std::collections::HashMap;
use std::path::PathBuf;

use trino_asset_pipeline::{Manifest, Platform, bake_model, bake_scene, resolve_source};
use trino_core::render3d::tessellate;
use trino_core::scene::{draw_nodes, draw_nodes_in};
use trino_core::{
    BakedScene, Camera3, Caps, Cells, Color, Light, Mat34, Material, Mesh, ModelId, ModelParams,
    Renderer, SceneNode, SpriteId, SpriteParams, Transform3, Vec2,
};

const SCREEN: Vec2 = Vec2::new(320.0, 240.0);

fn assets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets")
}

/// Every model of the repo manifest, baked for PC, by handle.
fn baked_models() -> HashMap<u32, Vec<u8>> {
    let root = assets();
    let manifest = Manifest::load(&root.join("manifest.toml")).unwrap();
    manifest
        .models
        .iter()
        .map(|(name, decl)| {
            let source = resolve_source(&root, Platform::Pc, &decl.file).unwrap();
            let blob = bake_model(&source, &decl.options()).unwrap();
            (trino_core::asset_id(&format!("models/{name}")), blob)
        })
        .collect()
}

/// A renderer that tessellates every model draw on the CPU and counts.
struct Counting {
    meshes: HashMap<u32, Vec<u8>>,
    camera: Camera3,
    light: Light,
    draws: Vec<ModelId>,
    unknown: Vec<ModelId>,
    tris: u32,
    caps: Caps,
}

impl Counting {
    fn new(meshes: HashMap<u32, Vec<u8>>) -> Self {
        Counting {
            meshes,
            camera: Camera3::default(),
            light: trino_core::DEFAULT_LIGHT,
            draws: Vec::new(),
            unknown: Vec::new(),
            tris: 0,
            caps: Caps::N64,
        }
    }

    fn reset(&mut self) {
        self.draws.clear();
        self.unknown.clear();
        self.tris = 0;
    }
}

impl Renderer for Counting {
    fn caps(&self) -> &Caps {
        &self.caps
    }
    fn begin_frame(&mut self, _clear: Color) {}
    fn draw_sprite(&mut self, _: SpriteId, _: Vec2, _: &SpriteParams) {}
    fn set_camera(&mut self, camera: &Camera3) {
        self.camera = *camera;
    }
    fn set_light(&mut self, light: &Light) {
        self.light = *light;
    }
    fn draw_model(&mut self, model: ModelId, t: &Transform3, m: Material, p: &ModelParams) {
        self.draw_model_matrix(model, &t.matrix(), m, p);
    }
    fn draw_model_matrix(&mut self, model: ModelId, matrix: &Mat34, _: Material, p: &ModelParams) {
        self.draws.push(model);
        let Some(blob) = self.meshes.get(&model.0) else {
            self.unknown.push(model);
            return;
        };
        let mesh = Mesh::from_tmdl(blob).unwrap();
        let mut n = 0;
        tessellate(
            &mesh,
            matrix,
            &self.camera,
            &self.light,
            p,
            SCREEN,
            &mut |_| n += 1,
        );
        self.tris += n;
    }
    fn end_frame(&mut self) {}
}

fn leak(bytes: Vec<u8>) -> &'static [u8] {
    Box::leak(bytes.into_boxed_slice())
}

#[test]
fn the_showcase_scene_loads_from_its_blob_and_draws_every_model() {
    let blob = bake_scene(&assets(), "scenes/showcase.scene.ron").unwrap();
    let scene = BakedScene::parse(leak(blob)).unwrap();
    let nodes: Vec<SceneNode> = scene.nodes().collect();
    assert!(nodes.len() > 10, "{} nodes", nodes.len());
    // Names are unique `/`-joined paths, and find() resolves suffixes.
    for n in &nodes {
        assert!(!n.name.is_empty());
        let last = n.name.rsplit('/').next().unwrap();
        assert!(scene.find(last).is_some(), "{}", n.name);
    }
    let camera = scene.camera();
    assert!(camera.fov_y > 0.1 && camera.fov_y < 3.0, "radians");

    let mut r = Counting::new(baked_models());
    r.set_camera(&camera);
    r.set_light(&scene.light());
    r.begin_frame(scene.clear());
    draw_nodes(&mut r, &nodes, &Mat34::IDENTITY, 0.0, camera.eye);
    r.end_frame();
    assert!(
        r.unknown.is_empty(),
        "scene uses unbaked models: {:?}",
        r.unknown
    );
    // One draw per model node whose LOD picks a model from the camera.
    let expected = nodes
        .iter()
        .filter(|n| n.model_from(camera.eye).is_some())
        .count();
    assert_eq!(r.draws.len(), expected);
    assert!(r.tris > 50, "the camera sees the level: {} tris", r.tris);

    // A root transform moves the whole level: pushed far behind the camera
    // nothing reaches the screen.
    let behind = (camera.eye - camera.target).normalized() * 500.0;
    let mut root = Mat34::IDENTITY;
    root.m[0][3] = behind.x;
    root.m[1][3] = behind.y;
    root.m[2][3] = behind.z;
    r.reset();
    draw_nodes(&mut r, &nodes, &root, 0.0, camera.eye);
    assert_eq!(r.tris, 0);
}

#[test]
fn the_interior_scene_culls_rooms_through_its_portals() {
    let blob = bake_scene(&assets(), "scenes/interior.scene.ron").unwrap();
    let scene = BakedScene::parse(leak(blob)).unwrap();
    let nodes: Vec<SceneNode> = scene.nodes().collect();
    let cells: Cells<16> = Cells::from_nodes(&nodes);
    assert_eq!(cells.cell_count(), 3);
    assert!(cells.portal_count() >= 2);

    let mut r = Counting::new(baked_models());
    let all = {
        draw_nodes(&mut r, &nodes, &Mat34::IDENTITY, 0.0, scene.camera().eye);
        assert!(r.unknown.is_empty());
        r.draws.len()
    };
    // Standing in the first room and facing away from the doorways, only
    // that room (and nodes outside every cell) is drawn.
    let eye = scene.camera().eye;
    let camera = Camera3 {
        eye,
        target: eye - (scene.camera().target - eye),
        ..scene.camera()
    };
    let visible = cells.visible(&camera, SCREEN);
    let home = cells.cell_of(eye).unwrap();
    assert_ne!(visible & (1 << home), 0, "the camera's own cell");
    r.reset();
    draw_nodes_in(&mut r, &nodes, &Mat34::IDENTITY, 0.0, eye, visible);
    let in_room = r.draws.len();
    assert!(in_room < all, "{in_room} of {all}");
    assert!(in_room > 0);
    // Every drawn node is in a visible cell or in none.
    let drawn_cells: Vec<u8> = nodes
        .iter()
        .filter(|n| n.model.is_some() && trino_core::vis::in_view(n.cell, visible))
        .map(|n| n.cell)
        .collect();
    assert_eq!(drawn_cells.len(), in_room);
}

/// `[scenes.*]` bake per platform: a project whose scene gives one entity
/// an N64 model and leaves another out of the 3DS — each platform's blob
/// carries its own variant, the PC one the scene as written.
#[test]
fn each_platform_bakes_its_own_scene_variant() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join("assets")).unwrap();
    std::fs::create_dir_all(root.join("scenes")).unwrap();
    std::fs::write(
        root.join("assets/manifest.toml"),
        "version = 1\n[scenes.level]\nfile = \"scenes/level.scene.ron\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("scenes/level.scene.ron"),
        r#"(version: 3, name: "level", entities: [
            (
                name: "tree",
                model: Some((path: "models/tree")),
                platforms: (n64: Some((model: Some("models/tree-low")))),
            ),
            (
                name: "statue",
                model: Some((path: "models/statue")),
                platforms: (n3ds: Some((disabled: true))),
            ),
        ])"#,
    )
    .unwrap();
    let assets = root.join("assets");
    let bake = |p: Platform| {
        let blob = trino_asset_pipeline::bake_scene_for(&assets, "scenes/level.scene.ron", p);
        BakedScene::parse(leak(blob.unwrap())).unwrap()
    };
    let id = |p: &str| Some(ModelId(trino_core::asset_id(p)));
    let pc = bake(Platform::Pc);
    assert_eq!(pc.find("tree").unwrap().model, id("models/tree"));
    assert!(pc.find("statue").is_some());
    let n64 = bake(Platform::N64);
    assert_eq!(n64.find("tree").unwrap().model, id("models/tree-low"));
    let n3ds = bake(Platform::N3ds);
    assert!(n3ds.find("statue").is_none());
    assert_eq!(n3ds.find("tree").unwrap().model, id("models/tree"));
    // `bake_scene` is the PC bake.
    let plain = bake_scene(&assets, "scenes/level.scene.ron").unwrap();
    assert_eq!(
        BakedScene::parse(leak(plain)).unwrap().node_count(),
        pc.node_count()
    );
}

/// Issue #337: a level in two files, graded at the bake (`bake_grading`), is
/// the level in one, on both consoles.
#[test]
fn a_level_in_parts_is_graded_as_one_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let write = |file: &str, text: &str| {
        let file = root.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    write(
        "assets/manifest.toml",
        "version = 1\n[luts.warm]\nfile = \"luts/warm.png\"\n\
         [scenes.level]\nfile = \"scenes/level.scene.ron\"\nbake_grading = true\n",
    );
    std::fs::create_dir_all(root.join("assets/shared/luts")).unwrap();
    let lut = assets().join("shared/luts/selftest.png");
    std::fs::copy(lut, root.join("assets/shared/luts/warm.png")).unwrap();
    let level = |version: u32, parts: &str, entities: &str| {
        let text = format!(
            r#"(version: {version}, name: "level", {parts}
                environment: (post: Some((grading: Some("luts/warm")))), entities: [{entities}])"#
        );
        write("scenes/level.scene.ron", &text);
    };
    let assets = root.join("assets");
    let bake = || {
        let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();
        let decl = &manifest.scenes["level"];
        [Platform::N64, Platform::N3ds].map(|p| {
            let facts = trino_asset_pipeline::platform_model_facts(&assets, p);
            trino_asset_pipeline::model::bake_console_scene(&assets, &manifest, decl, p, p, &facts)
                .unwrap()
        })
    };
    let (own, part) = (r#"(name: "own"),"#, r#"(name: "gate", tags: ["door"])"#);
    level(11, "", &format!("{own}{part}"));
    let one = bake();
    level(17, r#"parts: ["level/north"],"#, own);
    let north = format!(r#"(version: 11, name: "north", entities: [{part}])"#);
    write("scenes/level/north.scene.ron", &north);
    assert!(one == bake());
    let scene = BakedScene::parse(leak(one[0].clone())).unwrap();
    assert!(scene.find("gate").is_some());
}
