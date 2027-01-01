//! A project that asks for no levels of detail bakes, on every platform, to
//! the bytes it baked to before there were any (issue #376): what is stored
//! here was written by the engine of `main` at 88fe6c0c.

use std::path::Path;

use trino_asset_pipeline::{Platform, bake_all};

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

#[test]
fn a_project_without_levels_bakes_as_it_did() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let fnv = |h: u64, bytes: &[u8]| {
        bytes
            .iter()
            .fold(h, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3))
    };
    let made = [Platform::Pc, Platform::Web, Platform::N64, Platform::N3ds].map(|platform| {
        let out = dir.path().join(format!("out/{platform:?}"));
        bake_all(&dir.path().join("assets"), platform, &out).unwrap();
        let mut files: Vec<_> = std::fs::read_dir(&out)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        let all = files.iter().fold(0xcbf2_9ce4_8422_2325, |h, p| {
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
