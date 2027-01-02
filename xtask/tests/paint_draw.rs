//! A painted instance draws the same pixels from the scene the editor and the
//! scene player resolve as from the baked one (issue #372). GPU-gated like the
//! goldens.

use std::collections::BTreeMap;
use std::path::PathBuf;

use trino_asset_pipeline::Manifest;
use trino_asset_pipeline::model::{ModelOptions, bake_model};
use trino_asset_pipeline::paint::{Channel, Paint, PaintMesh, Texel, Where, fill};
use trino_asset_pipeline::products::{self, MapMeshes, Request, Stages};
use trino_core::scene::{BakedScene, NodeAccess, NodeView, SceneNode, draw_nodes};
use trino_core::{
    Camera3, Color, DEFAULT_LIGHT, EntityStore, Eye, Mat34, Material, ModelId, Renderer,
    StereoSettings, Vec3, asset_id,
};
use trino_platform_pc::StereoView;
use trino_platform_pc::{PcRenderer, SimProfile};
use trino_scene::{Library, Scene, Target, resolve_for};

const BOX: &str = "(shape: Box(size: (1.5, 1.5, 1.5)), color: (220, 210, 200, 255), pivot: Bottom)";
const SLAB: &str =
    "(shape: Box(size: (8.0, 0.5, 8.0)), color: (120, 140, 110, 255), pivot: Bottom)";

const SCENE: &str = r#"(version: 18, name: "s", entities: [
    (name: "ground", static: true, transform: (pos: (0.0, -0.5, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/slab"))),
    (name: "painted", transform: (pos: (-1.2, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/box")), paint: Some("paint/painted")),
    (name: "risen", transform: (pos: (1.2, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/box")), auto_masks: [Ground(height: 2.0)]),
])"#;

#[test]
fn editor_player_and_bake_draw_the_same() {
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let dir = repo.join("target/test-projects/paint-draw");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let models: BTreeMap<String, Vec<u8>> = [("models/box", BOX), ("models/slab", SLAB)]
        .into_iter()
        .map(|(name, prim)| {
            let path = dir.join(format!("{}.prim.ron", &name[7..]));
            std::fs::write(&path, prim).unwrap();
            let tmdl = bake_model(&path, &ModelOptions::default()).unwrap();
            (name.to_string(), tmdl)
        })
        .collect();
    let mesh = PaintMesh::from_tmdl(&models["models/box"]).unwrap();
    let mut paint = Paint::new(&mesh);
    let texel = Texel {
        value: 255,
        cover: 255,
    };
    let top = Where::parse("y > 1.0").unwrap();
    assert!(fill(&mut paint, &mesh, Channel::Dirt, texel, Some(&top)) > 0);
    std::fs::create_dir_all(dir.join("paint")).unwrap();
    std::fs::write(dir.join("paint/painted.tpnt"), paint.write()).unwrap();
    std::fs::write(dir.join("s.scene.ron"), SCENE).unwrap();

    let scene = Scene::from_ron(SCENE).unwrap();
    let lib = Library::default();
    let manifest = Manifest::load(&repo.join("assets/manifest.toml")).unwrap();
    let meshes = MapMeshes {
        models: &models,
        project: &dir,
    };
    let req = Request {
        scene: "s",
        target: Target::Pc,
        lib: &lib,
        manifest: &manifest,
        meshes: &meshes,
        stages: Stages::ALL,
        cancel: None,
    };
    let mut resolved = resolve_for(&scene, &lib, 0.0, Target::Pc);
    let made = products::generate(&resolved, &req);
    assert!(made.problems.is_empty(), "{:?}", made.problems);
    assert_eq!(made.blobs.len(), 2);
    let (tscn, _) = products::bake_scene(&dir, "s.scene.ron", &req, None).unwrap();
    let baked = BakedScene::parse(Box::leak(tscn.into_boxed_slice())).unwrap();
    let masks = products::apply_with_masks(&mut resolved, &made);

    let mut r = match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(r) => r,
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            return;
        }
    };
    for (name, tmdl) in &models {
        r.upload_mesh(ModelId(asset_id(name)), tmdl.clone());
    }
    for blob in &made.blobs {
        assert!(r.upload_mask(blob.id, &blob.bytes));
    }
    // One box in memory, and four bytes a vertex for each of its two masks.
    assert_eq!(r.mask_bytes(), 2 * 4 * mesh.positions.len() as u64);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 3.0, -5.0),
        target: Vec3::new(0.0, 0.5, 0.0),
        fov_y: 0.9,
        ..Camera3::DEFAULT
    };
    let frame = |r: &mut PcRenderer, draw: &dyn Fn(&mut PcRenderer)| {
        r.begin_frame(Color::BLACK);
        r.set_camera(&camera);
        r.set_light(&DEFAULT_LIGHT);
        draw(r);
        r.end_frame();
        r.read_offscreen()
    };
    // As the editor and the scene player draw: the resolved items.
    let resolved_frame = |r: &mut PcRenderer, painted: bool| {
        frame(r, &|r| {
            for (item, mask) in resolved.items.iter().zip(&masks) {
                let Some((model, _)) = &item.model else {
                    continue;
                };
                let access = NodeAccess::NONE;
                let params = item.params_for(&access);
                r.set_draw_mask(mask.filter(|_| painted));
                item.draw_with(r, *model, &item.matrix, &params, &access);
                r.set_draw_mask(None);
            }
        })
    };
    let player = resolved_frame(&mut r, true);
    let differ = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(a, b)| a != b).count();
    // As a game draws its baked scene, by each call that does it: none is told
    // of the masks. (The painted nodes are not the first: a table looked up by
    // a one-node slice's index would paint the ground.)
    let nodes: Vec<SceneNode> = baked.nodes().collect();
    let mut store: EntityStore<8> = EntityStore::new();
    assert_eq!(store.spawn_nodes(&nodes), 3);
    let view = NodeView {
        root: &Mat34::IDENTITY,
        time: 0.0,
        eye: camera.eye,
        visible: u64::MAX,
        access: &NodeAccess::NONE,
    };
    type Call<'a> = (&'a str, &'a dyn Fn(&mut PcRenderer));
    let calls: [Call; 3] = [
        ("BakedScene::draw", &|r| baked.draw(r, &view)),
        ("draw_nodes", &|r| {
            draw_nodes(r, &nodes, &Mat34::IDENTITY, 0.0, camera.eye)
        }),
        ("EntityStore::draw", &|r| {
            store.draw(r, &Mat34::IDENTITY, 0.0, camera.eye)
        }),
    ];
    for (call, draw) in calls {
        let game = frame(&mut r, draw);
        assert_eq!(differ(&player, &game), 0, "{call}: bytes that differ");
    }
    // And the masks are on the picture.
    let plain = resolved_frame(&mut r, false);
    assert!(
        differ(&player, &plain) > 1000,
        "{}",
        differ(&player, &plain)
    );
    // A stereo frame draws each eye from a recording: the masks are in it.
    let mut stereo = pollster::block_on(PcRenderer::new_headless(SimProfile::N3ds)).unwrap();
    for (name, tmdl) in &models {
        stereo.upload_mesh(ModelId(asset_id(name)), tmdl.clone());
    }
    for blob in &made.blobs {
        assert!(stereo.upload_mask(blob.id, &blob.bytes));
    }
    // (The preview off is a mono frame, whatever the game asks for.)
    stereo.set_stereo_view(StereoView::Anaglyph);
    let eye = |r: &mut PcRenderer, painted: bool| {
        r.begin_frame(Color::BLACK);
        r.set_stereo(Some(&StereoSettings::new(0.35, 5.2)));
        r.set_camera(&camera);
        r.set_light(&DEFAULT_LIGHT);
        for (item, mask) in resolved.items.iter().zip(&masks) {
            let Some((model, _)) = &item.model else {
                continue;
            };
            r.set_draw_mask(mask.filter(|_| painted));
            r.draw_model_matrix(*model, &item.matrix, Material::VertexLit, &item.params);
            r.set_draw_mask(None);
        }
        r.end_frame();
        assert_eq!(r.stats().stereo.eyes, 2);
        r.read_eye(Eye::Right).unwrap()
    };
    let painted_eye = eye(&mut stereo, true);
    let plain_eye = eye(&mut stereo, false);
    assert!(
        differ(&painted_eye, &plain_eye) > 200,
        "{}",
        differ(&painted_eye, &plain_eye)
    );
    let (w, h) = r.internal_size();
    trino_golden::Goldens::new(&repo, "pc")
        .check("paint_instances", &(w, h, player))
        .unwrap_or_else(|e| panic!("{e}"));
}
