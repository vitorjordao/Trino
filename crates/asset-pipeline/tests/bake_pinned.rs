//! Scenes that existed before doors bake and export the bytes they did
//! (issue #377): hashes of what the engine before epic #381 (commit 88fe6c0c) gave for every
//! committed scene, on each target. A scene added since has nothing to
//! compare with and is left out; one of these that goes away fails.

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
        0x50c3a1f1918feccd,
    ),
    (
        "camp.scene.ron",
        "n64",
        0xa9668779c4f0bef8,
        0x5645015a43f9d4ba,
    ),
    (
        "camp.scene.ron",
        "3ds",
        0xa9668779c4f0bef8,
        0xdad3d016f13e71ba,
    ),
    (
        "camp.scene.ron",
        "web",
        0xa9668779c4f0bef8,
        0x951a69dfe65f1ee4,
    ),
    (
        "interior.scene.ron",
        "pc",
        0x616eaf2c9ae99c86,
        0x76b6f18f96f304d0,
    ),
    (
        "interior.scene.ron",
        "n64",
        0x616eaf2c9ae99c86,
        0xe68c4ff782465f3f,
    ),
    (
        "interior.scene.ron",
        "3ds",
        0x616eaf2c9ae99c86,
        0xb1a0a1d37b3b210b,
    ),
    (
        "interior.scene.ron",
        "web",
        0x616eaf2c9ae99c86,
        0x65007e8c190ac22d,
    ),
    (
        "lamplighter.scene.ron",
        "pc",
        0x11cf53bde241eb,
        0x16f83ac2fa515209,
    ),
    (
        "lamplighter.scene.ron",
        "n64",
        0xf2ed488ecd8be090,
        0x5416a517598462c,
    ),
    (
        "lamplighter.scene.ron",
        "3ds",
        0x41268ed0f1110028,
        0x854c292bdc744f55,
    ),
    (
        "lamplighter.scene.ron",
        "web",
        0x11cf53bde241eb,
        0x616fad5d6e242884,
    ),
    (
        "lanterns.scene.ron",
        "pc",
        0x5d4af4c9329c9216,
        0xd1dcfa560358a166,
    ),
    (
        "lanterns.scene.ron",
        "n64",
        0x5d4af4c9329c9216,
        0xe604bb8eb443b605,
    ),
    (
        "lanterns.scene.ron",
        "3ds",
        0x5d4af4c9329c9216,
        0x832da5202c415485,
    ),
    (
        "lanterns.scene.ron",
        "web",
        0x5d4af4c9329c9216,
        0x48b79be2a4430dab,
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
        0xee54037578164a0,
    ),
    (
        "physics-venue.scene.ron",
        "n64",
        0x7dfcadc5b37f848c,
        0xadfb9655acbdbb11,
    ),
    (
        "physics-venue.scene.ron",
        "3ds",
        0x7dfcadc5b37f848c,
        0x589b8a6987941729,
    ),
    (
        "physics-venue.scene.ron",
        "web",
        0x7dfcadc5b37f848c,
        0x3f5636082d0002bf,
    ),
    (
        "physics_playground.scene.ron",
        "pc",
        0xa213d9af63d06fa5,
        0xfd4fee6f78ad18c0,
    ),
    (
        "physics_playground.scene.ron",
        "n64",
        0xa213d9af63d06fa5,
        0xc4a5299feaf52975,
    ),
    (
        "physics_playground.scene.ron",
        "3ds",
        0xa213d9af63d06fa5,
        0xec3487c532fafebd,
    ),
    (
        "physics_playground.scene.ron",
        "web",
        0xa213d9af63d06fa5,
        0x71c00bc62ce4418b,
    ),
    (
        "post-reference.scene.ron",
        "pc",
        0x4ffe7ca27e012109,
        0x46f4ed79e2085e9e,
    ),
    (
        "post-reference.scene.ron",
        "n64",
        0x4ffe7ca27e012109,
        0x175f036be51936fb,
    ),
    (
        "post-reference.scene.ron",
        "3ds",
        0x4ffe7ca27e012109,
        0x43902f4e9903ac7f,
    ),
    (
        "post-reference.scene.ron",
        "web",
        0x4ffe7ca27e012109,
        0x1bc5632add37c199,
    ),
    (
        "selftest-tier.scene.ron",
        "pc",
        0x8317cc7d45069738,
        0x3993911ed65d6da5,
    ),
    (
        "selftest-tier.scene.ron",
        "n64",
        0x8317cc7d45069738,
        0xa6505d20d30519f0,
    ),
    (
        "selftest-tier.scene.ron",
        "3ds",
        0x8317cc7d45069738,
        0x56b0ef8de19a0a10,
    ),
    (
        "selftest-tier.scene.ron",
        "web",
        0x8317cc7d45069738,
        0xeacc2681023123e6,
    ),
    (
        "showcase.scene.ron",
        "pc",
        0xf9051143c8996e10,
        0x278dae5ea1c922f7,
    ),
    (
        "showcase.scene.ron",
        "n64",
        0x1d663fdc62ea1a4f,
        0xa4d39f2f6b812c06,
    ),
    (
        "showcase.scene.ron",
        "3ds",
        0xf9051143c8996e10,
        0xfeaae2a0179a37f6,
    ),
    (
        "showcase.scene.ron",
        "web",
        0xf9051143c8996e10,
        0xa0048efdf1f3d528,
    ),
    (
        "striders.scene.ron",
        "pc",
        0x5d321efadbc3dad8,
        0x2c856e7c22ced34a,
    ),
    (
        "striders.scene.ron",
        "n64",
        0x5d321efadbc3dad8,
        0x7931ff5003e265c3,
    ),
    (
        "striders.scene.ron",
        "3ds",
        0x5d321efadbc3dad8,
        0x8bd7f69575a2227,
    ),
    (
        "striders.scene.ron",
        "web",
        0x5d321efadbc3dad8,
        0xc44608eed4ee1141,
    ),
];

/// What every exported node gained with painted masks (issue #372), left out of
/// the text hashed: the pins go on meaning that nothing else moved.
const MASK_LINES: &str = "        #[cfg(not(any(target_os = \"none\", target_os = \"horizon\")))]\n        mask: None,\n";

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
        // A scene added since the base has nothing to compare with.
        if !PINNED.iter().any(|p| p.0 == name) {
            continue;
        }
        let scene = Scene::load(file).unwrap();
        for (label, target) in TARGETS {
            let blob = bake::to_tscn_for(&scene, &lib, target).0;
            let code = codegen::to_rust_for(&scene, &lib, target).0;
            let code = code.replace(MASK_LINES, "");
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
