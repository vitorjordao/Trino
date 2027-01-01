//! Levels of detail made by the bake (issue #376, ADR 0132): the manifest's
//! `lods`, through the public API.

use std::path::{Path, PathBuf};

use trino_asset_pipeline::{
    BakeMode, Manifest, Platform, bake_all, bake_recorded, generated_lods, manifest_model_facts,
};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

const BALL: &str = "(shape: Sphere(radius: 1.0), color: (200, 180, 160, 255), segments: 32)";

/// A project with one placeholder ball, its manifest entry ending in `more`.
fn project(more: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path().join("assets/shared/models");
    std::fs::create_dir_all(&at).unwrap();
    std::fs::write(at.join("ball.prim.ron"), BALL).unwrap();
    let text = format!("version = 1\n[models.ball]\nfile = \"models/ball.prim.ron\"\n{more}\n");
    std::fs::write(dir.path().join("assets/manifest.toml"), text).unwrap();
    dir
}

fn files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_file())
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            (name, std::fs::read(&p).unwrap())
        })
        .collect();
    out.sort();
    out
}

#[test]
fn the_bake_makes_the_levels_and_says_how_far_each_is() {
    let dir = project("lods = { error = [0.01, 0.05, 0.2] }");
    let (assets, out) = (dir.path().join("assets"), dir.path().join("out"));
    for platform in [Platform::Pc, Platform::Web, Platform::N64, Platform::N3ds] {
        let report = bake_all(&assets, platform, &out).unwrap();
        let models: Vec<_> = report
            .entries
            .iter()
            .filter(|e| e.kind == "model")
            .collect();
        let names: Vec<_> = models.iter().map(|e| e.logical.as_str()).collect();
        assert_eq!(
            names,
            [
                "models/ball",
                "models/ball.lod1",
                "models/ball.lod2",
                "models/ball.lod3"
            ],
            "{platform:?}"
        );
    }
    let said = generated_lods(&out).unwrap();
    assert_eq!(said.len(), 3);
    for ((path, of, error), most) in said.iter().zip([0.01, 0.05, 0.2]) {
        assert_eq!(of, "models/ball");
        assert!(*error > 0.0 && *error <= most, "{path}: {error}");
    }
    // What a scene is told is the same, with the triangles.
    let facts = manifest_model_facts(&assets);
    let lods = &facts.lods["models/ball"];
    let got: Vec<_> = lods.iter().map(|l| (l.path.clone(), l.error)).collect();
    let want: Vec<_> = said.iter().map(|(p, _, e)| (p.clone(), *e)).collect();
    assert_eq!(got, want);
    assert!(lods.windows(2).all(|w| w[1].tris < w[0].tris));
}

#[test]
fn a_kept_level_keeps_its_error() {
    let dir = project("lods = { levels = 2 }");
    let (assets, out) = (dir.path().join("assets"), dir.path().join("out"));
    let bake = || bake_recorded(&assets, Platform::Pc, &out, 2, BakeMode::Changed).unwrap();
    assert!(bake().rebaked.contains(&"models/ball.lod2".into()));
    let first = files(&out);
    assert!(bake().rebaked.is_empty());
    assert_eq!(files(&out), first);
    // Another error is another level.
    let manifest = assets.join("manifest.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(
        &manifest,
        text.replace("levels = 2", "error = [0.004, 0.2]"),
    )
    .unwrap();
    assert_eq!(bake().rebaked, ["models/ball.lod2"]);
    assert_ne!(files(&out), first);
}

/// Off means the same: the model beside its levels, and every other file, is
/// what it was without `lods`.
#[test]
fn no_lods_same_bytes() {
    let plain = project("");
    let with = project("lods = { levels = 3 }");
    let baked = |dir: &tempfile::TempDir| {
        let out = dir.path().join("out");
        bake_all(&dir.path().join("assets"), Platform::Pc, &out).unwrap();
        files(&out)
    };
    let (plain, with) = (baked(&plain), baked(&with));
    for (name, bytes) in &plain {
        if name == "index.toml" {
            assert!(!String::from_utf8_lossy(bytes).contains("lod"));
            continue;
        }
        let same = with.iter().find(|(n, _)| n == name).unwrap();
        assert!(same.1 == *bytes, "{name}");
    }
    assert_eq!(with.len(), plain.len() + 3);
}

#[test]
fn a_wrong_declaration_names_the_model() {
    for (more, says) in [
        ("lods = { }", "model `ball`: lods: give `levels`"),
        ("lods = { levels = 9 }", "model `ball`: lods: 9 levels"),
        ("lods = { error = [0.1, 0.05] }", "error 0.05 of level 2"),
        (
            "lods = { levels = 1, lock = \"edges\" }",
            "unknown variant `edges`",
        ),
        (
            "lods = { levels = 1 }\n[models.\"ball.lod1\"]\nfile = \"models/ball.prim.ron\"",
            "`ball.lod1`: `lods` of `ball` makes a model of this name",
        ),
    ] {
        let dir = project(more);
        let e = Manifest::load(&dir.path().join("assets/manifest.toml")).unwrap_err();
        assert!(e.contains(says), "{more}: {e}");
    }
}

/// Levels of the engine's own models by their bytes and their error: twice
/// the same run on one host proves nothing of another compiler's, so the three
/// systems of CI compare with what one of them wrote here.
///
/// What is pinned is the level's mesh with its skeleton. The clips beside it,
/// and a placeholder's sphere, take the system's own sine, which was so before
/// there were levels.
#[test]
fn two_bakes_same_bytes() {
    use trino_asset_pipeline::model::{bake_model_measured, load_mesh_with};
    use trino_asset_pipeline::simplify::{SimplifyOptions, simplify};
    let fnv = |b: &[u8]| {
        b.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3)
        })
    };
    let assets = root().join("assets");
    let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();
    let mut got = Vec::new();
    for (name, errors) in MODELS {
        let decl = &manifest.models[*name];
        let source =
            trino_asset_pipeline::resolve_source(&assets, Platform::Pc, &decl.file).unwrap();
        let mut opts = decl.options_for(Platform::Pc, name);
        let mut mesh = load_mesh_with(&source, &opts).unwrap();
        if let Some(s) = &mut mesh.skeleton {
            s.clips.clear();
        }
        for error in *errors {
            let level = SimplifyOptions::with_error(*error);
            let made = simplify(&mesh, &level);
            let bits = made.error.to_le_bytes();
            let bytes = [&made.mesh.encode().unwrap()[..], &bits].concat();
            got.push((*name, made.mesh.indices.len() / 3, fnv(&bytes)));
            opts.simplify = Some(level);
            let bake = || bake_model_measured(&source, &opts).unwrap();
            assert!(bake() == bake(), "{name}");
        }
    }
    assert!(got == WANT, "{got:#x?}");
}

const MODELS: &[(&str, &[f32])] = &[
    ("robot", &[0.04, 0.12]),
    ("windmill", &[0.04, 0.12]),
    ("strider", &[0.01, 0.04]),
    ("c64_boar", &[0.01, 0.04]),
    ("lamplighter", &[0.01, 0.04]),
];
const WANT: &[(&str, usize, u64)] = &[
    ("robot", 132, 0x783213f3b0b035f4),
    ("robot", 80, 0xd87928c8975e3923),
    ("windmill", 324, 0xb017309f87c64e89),
    ("windmill", 308, 0x84e11e905d1e9744),
    ("strider", 156, 0x5b0bfc1b8e3c4ba1),
    ("strider", 140, 0xa4cded707c45b6d0),
    ("c64_boar", 70, 0x450db869d2cf4f9a),
    ("c64_boar", 62, 0x92a90e29e3a75687),
    ("lamplighter", 5274, 0xa177f63aaa0a8c99),
    ("lamplighter", 1460, 0x91f43c635b84f78d),
];
