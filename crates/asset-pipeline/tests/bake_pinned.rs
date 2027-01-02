//! Scenes that existed before doors bake and export the bytes they did
//! (issue #377): hashes of what the epic's base (88fe6c0c) gave for every
//! committed scene, on each target. A scene added since has nothing to
//! compare with and is left out; one of these that goes away fails. The code's
//! hashes are those with each node's `mask: None` (issue #372); the blobs'
//! have not moved.

use std::path::PathBuf;

use trino_scene::{Library, Scene, Target, bake, codegen};

const TARGETS: [(&str, Target); 4] = [
    ("pc", Target::Pc),
    ("n64", Target::N64),
    ("3ds", Target::N3ds),
    ("web", Target::Web),
];

/// Scene, target, the baked blob's hash, the exported code's.
const PINNED: &[(&str, &str, u64, u64)] = &[
    (
        "camp.scene.ron",
        "pc",
        0xa9668779c4f0bef8,
        0x69a4390e1c73be65,
    ),
    (
        "camp.scene.ron",
        "n64",
        0xa9668779c4f0bef8,
        0x25e7da0caa425e02,
    ),
    (
        "camp.scene.ron",
        "3ds",
        0xa9668779c4f0bef8,
        0xb26c2f3eb2aa9b02,
    ),
    (
        "camp.scene.ron",
        "web",
        0xa9668779c4f0bef8,
        0xe47d2088fe13bf74,
    ),
    (
        "interior.scene.ron",
        "pc",
        0x616eaf2c9ae99c86,
        0x3683dcc0c9743db0,
    ),
    (
        "interior.scene.ron",
        "n64",
        0x616eaf2c9ae99c86,
        0xfb0dfebed46e33af,
    ),
    (
        "interior.scene.ron",
        "3ds",
        0x616eaf2c9ae99c86,
        0x968abaedaf6c588b,
    ),
    (
        "interior.scene.ron",
        "web",
        0x616eaf2c9ae99c86,
        0xc8e04338f63289ed,
    ),
    (
        "lamplighter.scene.ron",
        "pc",
        0x11cf53bde241eb,
        0xd83ac5bdaa8649c1,
    ),
    (
        "lamplighter.scene.ron",
        "n64",
        0xf2ed488ecd8be090,
        0x9375f20fa2433e7c,
    ),
    (
        "lamplighter.scene.ron",
        "3ds",
        0x41268ed0f1110028,
        0x6e3e5010c32a18d,
    ),
    (
        "lamplighter.scene.ron",
        "web",
        0x11cf53bde241eb,
        0x3918bc246adb07e4,
    ),
    (
        "lanterns.scene.ron",
        "pc",
        0x5d4af4c9329c9216,
        0xc6d8f58352d3a96,
    ),
    (
        "lanterns.scene.ron",
        "n64",
        0x5d4af4c9329c9216,
        0x1b25610eb3879f7d,
    ),
    (
        "lanterns.scene.ron",
        "3ds",
        0x5d4af4c9329c9216,
        0xf3178a4ae625adfd,
    ),
    (
        "lanterns.scene.ron",
        "web",
        0x5d4af4c9329c9216,
        0xe2ff83e0cb0e8393,
    ),
    (
        "main.scene.ron",
        "pc",
        0xb73a5a7d8239cdd5,
        0xe62cee0a56842a7a,
    ),
    (
        "main.scene.ron",
        "n64",
        0xb73a5a7d8239cdd5,
        0x3caaf050568efa55,
    ),
    (
        "main.scene.ron",
        "3ds",
        0xb73a5a7d8239cdd5,
        0x28c11d7c79845025,
    ),
    (
        "main.scene.ron",
        "web",
        0xb73a5a7d8239cdd5,
        0x5a29c84ad9388053,
    ),
    (
        "physics-venue.scene.ron",
        "pc",
        0x7dfcadc5b37f848c,
        0xc6921862e285d710,
    ),
    (
        "physics-venue.scene.ron",
        "n64",
        0x7dfcadc5b37f848c,
        0xfc6c3d7e66958739,
    ),
    (
        "physics-venue.scene.ron",
        "3ds",
        0x7dfcadc5b37f848c,
        0x355d9fe6a63ca031,
    ),
    (
        "physics-venue.scene.ron",
        "web",
        0x7dfcadc5b37f848c,
        0x876c25fd73227fbf,
    ),
    (
        "physics_playground.scene.ron",
        "pc",
        0xa213d9af63d06fa5,
        0x6b2db0fa9b6ad020,
    ),
    (
        "physics_playground.scene.ron",
        "n64",
        0xa213d9af63d06fa5,
        0xe4ca4807acc7eb6d,
    ),
    (
        "physics_playground.scene.ron",
        "3ds",
        0xa213d9af63d06fa5,
        0x650ab213c5ce9385,
    ),
    (
        "physics_playground.scene.ron",
        "web",
        0xa213d9af63d06fa5,
        0xeeeb813a83bfc90b,
    ),
    (
        "post-reference.scene.ron",
        "pc",
        0x4ffe7ca27e012109,
        0xe1800d569873c846,
    ),
    (
        "post-reference.scene.ron",
        "n64",
        0x4ffe7ca27e012109,
        0xba7e294aabeca90b,
    ),
    (
        "post-reference.scene.ron",
        "3ds",
        0x4ffe7ca27e012109,
        0x4554ff9fcc7f568f,
    ),
    (
        "post-reference.scene.ron",
        "web",
        0x4ffe7ca27e012109,
        0xb3e879f81f4b2a61,
    ),
    (
        "selftest-tier.scene.ron",
        "pc",
        0x8317cc7d45069738,
        0x3374f6d0dee6b78d,
    ),
    (
        "selftest-tier.scene.ron",
        "n64",
        0x8317cc7d45069738,
        0x8983f322c2a82550,
    ),
    (
        "selftest-tier.scene.ron",
        "3ds",
        0x8317cc7d45069738,
        0x2d474a3e55de930,
    ),
    (
        "selftest-tier.scene.ron",
        "web",
        0x8317cc7d45069738,
        0x4de1694031952be,
    ),
    (
        "showcase.scene.ron",
        "pc",
        0xf9051143c8996e10,
        0x2ce49dfb0dd0f54f,
    ),
    (
        "showcase.scene.ron",
        "n64",
        0x1d663fdc62ea1a4f,
        0xbbf4fd6e9e049ad6,
    ),
    (
        "showcase.scene.ron",
        "3ds",
        0xf9051143c8996e10,
        0x7c00dce6edad9cbe,
    ),
    (
        "showcase.scene.ron",
        "web",
        0xf9051143c8996e10,
        0xbacd3d99f6327e60,
    ),
    (
        "striders.scene.ron",
        "pc",
        0x5d321efadbc3dad8,
        0x8583c24281c18c2a,
    ),
    (
        "striders.scene.ron",
        "n64",
        0x5d321efadbc3dad8,
        0x99e7a6a05f41f123,
    ),
    (
        "striders.scene.ron",
        "3ds",
        0x5d321efadbc3dad8,
        0xf7aa4af2a421b2a7,
    ),
    (
        "striders.scene.ron",
        "web",
        0x5d321efadbc3dad8,
        0x2390babe1ab431c1,
    ),
];

fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

#[test]
fn committed_scenes_bake_and_export_what_they_did() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut lib = Library::load(&root);
    lib.model_bounds = trino_asset_pipeline::manifest_model_bounds(&root.join("assets"));
    let mut files: Vec<_> = std::fs::read_dir(root.join("scenes"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.to_string_lossy().ends_with(".scene.ron"))
        .collect();
    files.sort();
    let mut got = Vec::new();
    for file in &files {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        if !PINNED.iter().any(|p| p.0 == name) {
            continue;
        }
        let scene = Scene::load(file).unwrap();
        for (label, target) in TARGETS {
            let blob = bake::to_tscn_for(&scene, &lib, target).0;
            let code = codegen::to_rust_for(&scene, &lib, target).0;
            got.push((name.clone(), label, hash(&blob), hash(code.as_bytes())));
        }
    }
    let table: String = got
        .iter()
        .map(|(n, t, b, c)| format!("    (\"{n}\", \"{t}\", {b:#x}, {c:#x}),\n"))
        .collect();
    let same = got.len() == PINNED.len()
        && got
            .iter()
            .zip(PINNED)
            .all(|(g, p)| (g.0.as_str(), g.1, g.2, g.3) == *p);
    assert!(same, "the bytes of a committed scene changed:\n{table}");
}
