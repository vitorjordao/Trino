//! A project that asks for no levels of detail bakes, on every platform, to
//! the bytes it baked to before there were any (issue #376): what is stored
//! here was written by the engine of `main` at 88fe6c0c.

use std::path::Path;

use trino_asset_pipeline::console_models;
use trino_asset_pipeline::products::console_scene;
use trino_asset_pipeline::{Manifest, Platform, bake_all};

/// Masters without a sine in them (a sphere's points are each system's own),
/// and a scene that changes them by hand.
fn project(root: &Path) {
    let engine = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/shared/models");
    let models = root.join("assets/shared/models");
    std::fs::create_dir_all(&models).unwrap();
    std::fs::create_dir_all(root.join("scenes")).unwrap();
    for (from, to) in [
        ("castle64/block_brick.glb", "brick.glb"),
        ("castle64/boar.glb", "boar.glb"),
    ] {
        std::fs::copy(engine.join(from), models.join(to)).unwrap();
    }
    let write = |file: &str, text: &str| std::fs::write(root.join(file), text).unwrap();
    write(
        "assets/shared/models/box.prim.ron",
        "(shape: Box(size: (1.0, 2.0, 1.0)), color: (200, 180, 160, 255))",
    );
    write(
        "assets/manifest.toml",
        "version = 1\n\
         [models.brick]\nfile = \"models/brick.glb\"\n\
         [models.boar]\nfile = \"models/boar.glb\"\nmirror_x = true\n\
         [models.box]\nfile = \"models/box.prim.ron\"\n\
         ao = { strength = 0.5, distance = 0.5, rays = 16 }\n\
         [scenes.yard]\nfile = \"scenes/yard.scene.ron\"\n",
    );
    write(
        "scenes/yard.scene.ron",
        "(version: 11, name: \"yard\", entities: [\
         (name: \"boar\", model: Some((path: \"models/boar\", lod: [\
         (distance: 12.0, path: Some(\"models/brick\")), (distance: 40.0)])),\
         collider: Some((shape: Auto))),\
         (name: \"box\", transform: (pos: (3.0, 0.0, 1.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: \"models/box\")))])",
    );
}

const FNV: u64 = 0xcbf2_9ce4_8422_2325;

fn fnv(h: u64, bytes: &[u8]) -> u64 {
    let step = |h: u64, b: &u8| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3);
    bytes.iter().fold(h, step)
}

#[test]
fn a_project_without_levels_bakes_as_it_did() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let made = [Platform::Pc, Platform::Web, Platform::N64, Platform::N3ds].map(|platform| {
        let out = dir.path().join(format!("out/{platform:?}"));
        bake_all(&dir.path().join("assets"), platform, &out).unwrap();
        let mut files: Vec<_> = std::fs::read_dir(&out)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        let all = files.iter().fold(FNV, |h, p| {
            let name = p.file_name().unwrap().to_string_lossy();
            fnv(fnv(h, name.as_bytes()), &std::fs::read(p).unwrap())
        });
        (files.len(), all)
    });
    assert_eq!(made, WANT, "{made:#018x?}");
}

/// The files of a bake and the hash of their names and bytes (the same on all
/// four: nothing here has a platform of its own).
const WANT: [(usize, u64); 4] = [(5, 0x8933_63fc_c857_9cc9); 4];

/// What a console's image takes, by its own code (`console_models::bake` and
/// `console_scene`): each model, and each scene for each hardware tier. Here
/// the N64 has a master of its own, one model is the PC's alone, and each
/// console's two tiers draw another scene. (The New 3DS's is without the box:
/// one only hidden there, as this test had it, leaves its collider since #381.)
#[test]
fn a_console_image_without_levels_is_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    project(root);
    let write = |file: &str, text: &str| {
        std::fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
        std::fs::write(root.join(file), text).unwrap();
    };
    write(
        "assets/n64/models/box.prim.ron",
        "(shape: Box(size: (1.0, 1.5, 1.0)), color: (90, 180, 160, 255))",
    );
    let text = std::fs::read_to_string(root.join("assets/manifest.toml")).unwrap();
    let more = "[models.desk]\nfile = \"models/box.prim.ron\"\nplatforms = [\"pc\"]\n\
                [scenes.hall]\nfile = \"scenes/hall.scene.ron\"\n";
    write("assets/manifest.toml", &(text + more));
    write(
        "scenes/hall.scene.ron",
        "(version: 11, name: \"hall\", entities: [\
         (name: \"box\", model: Some((path: \"models/box\")), collider: Some((shape: Auto)),\
         platforms: (n64_expanded: Some((model: Some(\"models/brick\"))),\
         n3ds_new: Some((disabled: true)))),\
         (name: \"desk\", model: Some((path: \"models/desk\")),\
         collider: Some((shape: Auto)))])",
    );
    let assets = root.join("assets");
    let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();
    let made = [Platform::N64, Platform::N3ds].map(|platform| {
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        let models = console_models::bake(&assets, &manifest, platform).unwrap();
        assert!(models.left_out.is_empty());
        for m in &models.models {
            files.push((m.logical.clone(), models.blobs[&m.logical].clone()));
        }
        for (name, decl) in &manifest.scenes {
            let made = console_scene(&assets, &manifest, decl, platform, &models).unwrap();
            assert!(made.files.is_empty());
            files
                .extend((made.tscn.into_iter()).map(|t| (format!("{name} {:?}", t.tier), t.bytes)));
        }
        let all = files
            .iter()
            .fold(FNV, |h, (name, bytes)| fnv(fnv(h, name.as_bytes()), bytes));
        (files.len(), all)
    });
    assert_eq!(made, WANT_CONSOLES, "{made:#018x?}");
}

/// Of the N64 and of the 3DS, by the code of `main` before the levels
/// (88fe6c0c: `bake_model` and `bake_console_scene`).
const WANT_CONSOLES: [(usize, u64); 2] = [(6, 0xcfe4_319e_4f32_5013), (6, 0xdb35_15f5_38ef_670f)];
