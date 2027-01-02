//! Issue #374: a scene's plants in a game made of exported code. `scene
//! export` names the plant blobs (`PLANTS`), and
//! `trino_core::foliage::draw_plants` draws them: the exported scene and its
//! baked twin give the same frame. `fixtures/plants_export.rs` is the module
//! the real binary writes for the yard below (`TRINO_BLESS=1` rewrites it).

use std::path::{Path, PathBuf};
use std::process::Command;

use trino_core::foliage::{FoliageView, draw_plants};
use trino_core::scene::{SceneNode, draw_nodes};
use trino_core::{BakedScene, BlobId, GroupId, LoadState, Mat34, Platform, Renderer};
use trino_platform_pc::{PcAudio, PcPlatform, PcRenderer, SimProfile};
use trino_runner_pc::{GroupLoader, upload_assets};

#[allow(dead_code)]
mod exported {
    include!("fixtures/plants_export.rs");
}

const SCENE: &str = r#"(
    version: 18,
    name: "yard",
    environment: (camera: (eye: (0.0, 3.0, 7.0), target: (0.0, 0.0, 0.0), fov: 50.0)),
    entities: [
        (name: "street", vis: Some(Cell(size: (12.0, 8.0, 12.0), exterior: true)), children: [
            (name: "ground", model: Some((path: "models/ground"))),
            (name: "lawn", foliage: Some((rules: "foliage/lawn", area: Box((8.0, 2.0, 8.0))))),
        ]),
    ],
)
"#;

/// The yard as a project, its baked PC assets, and the module `scene export`
/// writes for it.
fn yard(dir: &Path, grouped: bool) -> (PathBuf, String) {
    let _ = std::fs::remove_dir_all(dir);
    for folder in ["assets/shared", "assets/foliage", "scenes"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    let write = |path: &str, text: &str| std::fs::write(dir.join(path), text).unwrap();
    write(
        "trino.toml",
        "[project]\nname = \"plants-export\"\ntitle = \"Yard\"\nplatforms = [\"pc\"]\n",
    );
    let group = match grouped {
        true => "groups = [\"level\"]\n\n[groups.level]\n",
        false => "",
    };
    write(
        "assets/manifest.toml",
        &format!(
            "version = 1\n\n[models.ground]\nfile = \"ground.prim.ron\"\n\n\
             [models.tuft]\nfile = \"tuft.prim.ron\"\n\n\
             [scenes.yard]\nfile = \"scenes/yard.scene.ron\"\n{group}"
        ),
    );
    write(
        "assets/shared/ground.prim.ron",
        "(shape: Plane(size: (10.0, 10.0)), color: (90, 90, 90, 255))",
    );
    write(
        "assets/shared/tuft.prim.ron",
        "(shape: Box(size: (0.1, 0.3, 0.1)), color: (60, 160, 40, 255), pivot: Bottom)",
    );
    write(
        "assets/foliage/lawn.foliage.ron",
        "(species: [(model: \"models/tuft\", per_m2: 4.0)], seed: 7)",
    );
    write("scenes/yard.scene.ron", SCENE);
    let o = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["scene", "export", "scenes/yard.scene.ron", "yard_gen.rs"])
        .current_dir(dir)
        .env_remove("TRINO_PROJECT")
        .output()
        .expect("spawn xtask");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let code = std::fs::read_to_string(dir.join("yard_gen.rs")).unwrap();
    let out = dir.join("target/assets/pc");
    trino_asset_pipeline::bake_all(
        &dir.join("assets"),
        trino_asset_pipeline::Platform::Pc,
        &out,
    )
    .unwrap();
    (out, code)
}

#[test]
fn an_exported_scene_draws_the_plants_its_baked_twin_draws() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let (out, code) = yard(&root.join("target/test-projects/plants-export"), false);
    let fixture = root.join("xtask/tests/fixtures/plants_export.rs");
    if std::env::var_os("TRINO_BLESS").is_some() {
        std::fs::write(&fixture, &code).unwrap();
    }
    let committed = std::fs::read_to_string(&fixture).unwrap();
    assert_eq!(
        committed.replace("\r\n", "\n"),
        code.replace("\r\n", "\n"),
        "the export drifted: TRINO_BLESS=1 rewrites it"
    );

    let assets = trino_asset_pipeline::load_dir(&out, None).unwrap();
    let blob = |id: BlobId| {
        (assets.blobs.iter())
            .find(|b| b.id == id.0)
            .map(|b| b.bytes.as_slice())
    };
    let tscn = blob(BlobId::from_path("scenes/yard")).expect("the baked scene");
    let baked = BakedScene::parse(Box::leak(tscn.to_vec().into_boxed_slice())).expect("TSCN");
    let nodes: Vec<SceneNode> = baked.nodes().collect();

    let mut r = match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(r) => r,
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            return;
        }
    };
    for m in &assets.models {
        r.upload_mesh(trino_core::ModelId(m.id), m.tmdl.clone());
    }
    let eye = exported::CAMERA.eye;
    let view = FoliageView::new(eye);
    // Whose scene, and with which rooms drawn (`None`: no plants asked for).
    let mut frame = |twin: bool, visible: Option<u64>| {
        r.begin_frame(exported::CLEAR);
        r.set_camera(&exported::CAMERA);
        r.set_light(&exported::LIGHT);
        let scene = if twin { &nodes } else { exported::NODES };
        draw_nodes(&mut r, scene, &Mat34::IDENTITY, 0.0, eye);
        let drawn = visible.map_or(0, |v| match twin {
            true => baked.draw_plants(&mut r, &view, v, blob),
            false => draw_plants(&mut r, &view, &exported::PLANTS, v, blob),
        });
        r.end_frame();
        (drawn, r.read_offscreen())
    };
    let bare = frame(false, None);
    let (of_twin, twin) = frame(true, Some(u64::MAX));
    let (of_code, code) = frame(false, Some(u64::MAX));
    assert!(of_code > 100, "{of_code} plants");
    assert_eq!(of_code, of_twin);
    assert!(code == twin, "the two frames differ");
    assert!(code != bare.1, "the plants show nowhere");
    // Both grow in the exterior room: with no room drawn, neither draws.
    assert_eq!(frame(false, Some(0)).0, 0);
    assert_eq!(frame(true, Some(0)).0, 0);
}

/// A scene in an asset group: its plants' blobs are the group's, so `draw_plants`
/// is answered by `Platform::group_blob`, as its documentation says.
#[test]
fn a_grouped_scenes_plants_are_the_groups_blobs() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let (out, _) = yard(&root.join("target/test-projects/plants-grouped"), true);
    let mut r = match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(r) => r,
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            return;
        }
    };
    let mut audio = PcAudio::new_offline(48_000);
    let mut platform = PcPlatform::new(&SimProfile::Native.caps());
    upload_assets(&out, &mut r, &mut audio, &mut platform, None).unwrap();
    let mut loader = GroupLoader::new(&out, &r, &mut platform);
    // Wait for the loading thread: with a frame's budget the pumps below can
    // all run before it has read anything.
    loader.set_budget(std::time::Duration::MAX);
    let level = GroupId::from_name("level");
    platform.load_group(level);
    for _ in 0..200 {
        loader.pump(&mut r, &mut audio, &mut platform);
    }
    assert_eq!(platform.group_state(level), LoadState::Ready);

    let view = FoliageView::new(exported::CAMERA.eye);
    r.begin_frame(exported::CLEAR);
    r.set_camera(&exported::CAMERA);
    let boot = draw_plants(&mut r, &view, &exported::PLANTS, u64::MAX, |id| {
        platform.blob(id)
    });
    let grouped = draw_plants(&mut r, &view, &exported::PLANTS, u64::MAX, |id| {
        platform.group_blob(id)
    });
    r.end_frame();
    assert_eq!(boot, 0, "boot has none of them");
    assert!(grouped > 100, "{grouped} plants");
}
