//! Asset origin, license policy, credits, and no-bake-impact tests (issue #403).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use trino_asset_pipeline::origin::{Credits, check_origins};
use trino_asset_pipeline::{BakeMode, Platform, bake_all, bake_recorded};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn xtask(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .current_dir(root())
        .env_remove("TRINO_PROJECT")
        .output()
        .expect("spawn xtask")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| {
        panic!(
            "{e}:\nstdout:\n{}\nstderr:\n{}",
            text(&o.stdout),
            text(&o.stderr)
        )
    })
}

fn write_png(path: &Path, text_chunks: &[(&str, &str)]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut out = Vec::new();
    {
        let mut e = png::Encoder::new(&mut out, 4, 4);
        e.set_color(png::ColorType::Rgba);
        for (k, v) in text_chunks {
            e.add_text_chunk((*k).into(), (*v).into()).unwrap();
        }
        let mut w = e.write_header().unwrap();
        w.write_image_data(&[200u8; 64]).unwrap();
        w.finish().unwrap();
    }
    std::fs::write(path, out).unwrap();
}

fn write_wav(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 22_050,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for i in 0..256 {
        w.write_sample(((i * 17) % 1000) as i16).unwrap();
    }
    w.finalize().unwrap();
}

/// Build a valid minimal single-triangle `.glb` with customizable `asset` header fields.
fn write_triangle_glb(
    path: &Path,
    generator: Option<&str>,
    copyright: Option<&str>,
    extras: Option<serde_json::Value>,
) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut bin = Vec::new();
    let positions: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    for p in &positions {
        for c in p {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    for _ in &positions {
        for c in [0.0f32, 0.0, 1.0] {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    let indices: [u16; 3] = [0, 1, 2];
    for idx in &indices {
        bin.extend_from_slice(&idx.to_le_bytes());
    }
    while bin.len() % 4 != 0 {
        bin.push(0);
    }

    let mut asset = serde_json::Map::new();
    asset.insert("version".into(), serde_json::json!("2.0"));
    if let Some(g) = generator {
        asset.insert("generator".into(), serde_json::json!(g));
    }
    if let Some(c) = copyright {
        asset.insert("copyright".into(), serde_json::json!(c));
    }
    if let Some(e) = extras {
        asset.insert("extras".into(), e);
    }

    let doc = serde_json::json!({
        "asset": asset,
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1}, "indices": 2}]}],
        "accessors": [
            {
                "bufferView": 0,
                "componentType": 5126,
                "count": 3,
                "type": "VEC3",
                "min": [0.0, 0.0, 0.0],
                "max": [1.0, 1.0, 0.0]
            },
            {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3"},
            {
                "bufferView": 2,
                "componentType": 5123,
                "count": 3,
                "type": "SCALAR"
            }
        ],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 36},
            {"buffer": 0, "byteOffset": 36, "byteLength": 36},
            {"buffer": 0, "byteOffset": 72, "byteLength": 6}
        ],
        "buffers": [{"byteLength": bin.len()}]
    });
    let mut json_bytes = serde_json::to_vec(&doc).unwrap();
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    let total_len = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut glb = Vec::with_capacity(total_len);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total_len as u32).to_le_bytes());
    glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(&json_bytes);
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend_from_slice(&bin);
    std::fs::write(path, glb).unwrap();
}

fn read_dir_tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(root, &p, out);
            } else {
                let rel = p
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel, std::fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// Adding or editing `origin` (or `[assets] licenses`) on any asset kind must
/// change zero baked bytes and trigger zero bake-record rebuilds.
#[test]
fn changing_only_origin_changes_no_baked_bytes_and_triggers_no_rebuild() {
    let tmp = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = tmp.path();
    let assets = root.join("assets");
    let shared = assets.join("shared");

    write_triangle_glb(
        &shared.join("models/box.glb"),
        Some("trino test"),
        None,
        None,
    );
    write_png(&shared.join("sprites/icon.png"), &[]);
    write_wav(&shared.join("sounds/pop.wav"));
    write_wav(&shared.join("music/loop.wav"));
    write_png(&shared.join("fonts/grid.png"), &[]);
    std::fs::create_dir_all(shared.join("data")).unwrap();
    std::fs::write(shared.join("data/info.txt"), "hello\n").unwrap();

    let base_manifest = r#"version = 1

[models.box]
file = "models/box.glb"

[sprites.icon]
file = "sprites/icon.png"
formats = { n64 = "CI4" }

[sounds.pop]
file = "sounds/pop.wav"

[music.loop]
file = "music/loop.wav"

[fonts.grid]
file = "fonts/grid.png"
cell = [2, 2]
chars = "AB"
formats = { n64 = "I4" }

[blobs.info]
file = "data/info.txt"
"#;

    let origin_manifest = format!(
        r#"{base_manifest}
[assets]
licenses = ["CC0-1.0", "CC-BY-4.0"]

[models.box.origin]
kind = "downloaded"
author = "Kay Lousberg"
source = "https://example.com/box"
license = "CC0-1.0"

[sprites.icon.origin]
kind = "generated"
tool = "PaintGen 2"
date = "2026-12-30"
plan = "paid"
prompt = "pixel icon"
source = "https://example.com/gen/1"
license = "CC-BY-4.0"
inputs = [
    "sketch.png — original by Alice",
    {{ file = "pal.png", origin = "original palette", license = "CC0-1.0" }},
]

[sounds.pop.origin]
kind = "original"
author = "Studio"

[music.loop.origin]
kind = "downloaded"
author = "Composer"
source = "https://example.com/loop"
license = "CC-BY-4.0"

[fonts.grid.origin]
kind = "original"
author = "Studio"

[blobs.info.origin]
kind = "original"
"#
    );

    std::fs::write(assets.join("manifest.toml"), base_manifest).unwrap();

    let clean_before = root.join("out-before");
    let clean_after = root.join("out-after");
    let rec_dir = root.join("out-rec");

    bake_all(&assets, Platform::Pc, &clean_before).unwrap();
    let r1 = bake_recorded(&assets, Platform::Pc, &rec_dir, 2, BakeMode::Changed).unwrap();
    assert!(!r1.rebaked.is_empty(), "first bake should build units");

    // Change ONLY origin metadata and `[assets] licenses`.
    std::fs::write(assets.join("manifest.toml"), &origin_manifest).unwrap();

    let r2 = bake_recorded(&assets, Platform::Pc, &rec_dir, 2, BakeMode::Changed).unwrap();
    assert!(
        r2.rebaked.is_empty(),
        "editing only origin triggered bake-record rebuilds: {:?}",
        r2.rebaked
    );

    bake_all(&assets, Platform::Pc, &clean_after).unwrap();
    assert_eq!(
        read_dir_tree(&clean_before),
        read_dir_tree(&clean_after),
        "baked bytes differed after editing only origin"
    );
}

/// Unknown keys inside `origin` (or `origin.inputs`) fail with an error naming
/// the asset and the unknown key.
#[test]
fn unknown_origin_key_errors_naming_the_asset() {
    let tmp = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let assets = tmp.path().join("assets");
    std::fs::create_dir_all(&assets).unwrap();

    let manifest_path = assets.join("manifest.toml");
    std::fs::write(
        &manifest_path,
        r#"version = 1

[models.lantern]
file = "models/lantern.glb"

[models.lantern.origin]
kind = "downloaded"
author = "KayKit"
bogus_key = "nope"
"#,
    )
    .unwrap();
    let err = trino_asset_pipeline::Manifest::load(&manifest_path).unwrap_err();
    assert!(
        err.contains("models/lantern") && err.contains("bogus_key"),
        "error must name asset and key: {err}"
    );

    // Unknown key inside a structured `inputs` entry also names the asset.
    std::fs::write(
        &manifest_path,
        r#"version = 1

[sprites.banner]
file = "sprites/banner.png"
formats = { n64 = "CI4" }

[sprites.banner.origin]
kind = "generated"
source = "https://example.com"
license = "CC0-1.0"
inputs = [{ origin = "sketch", extra_bad = 1 }]
"#,
    )
    .unwrap();
    let err = trino_asset_pipeline::Manifest::load(&manifest_path).unwrap_err();
    assert!(
        err.contains("sprites/banner") && err.contains("extra_bad"),
        "error must name asset and key: {err}"
    );
}

/// `assets credits` lists every outside asset once, grouped deterministically
/// by (author, source, license); `assets check` enforces `[assets] licenses`,
/// required fields, and honest outside-asset heuristics.
#[test]
fn credits_and_assets_check_enforce_licenses_fields_and_heuristics() {
    let tmp = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let proj = tmp.path();
    let p = proj.to_str().unwrap();

    std::fs::write(
        proj.join("trino.toml"),
        "[project]\nname = \"origtest\"\ntitle = \"OrigTest\"\nplatforms = [\"pc\"]\n",
    )
    .unwrap();

    let shared = proj.join("assets/shared");
    write_triangle_glb(
        &shared.join("models/door.glb"),
        Some("Khronos glTF Blender I/O v4.0"),
        None,
        None,
    );
    write_triangle_glb(
        &shared.join("models/arch.glb"),
        Some("Khronos glTF Blender I/O v4.0"),
        None,
        None,
    );
    write_triangle_glb(
        &shared.join("models/statue.glb"),
        Some("Meshy 4.0"),
        None,
        None,
    );
    write_triangle_glb(
        &shared.join("models/own.glb"),
        Some("trino gen-assets"),
        None,
        None,
    );
    write_triangle_glb(
        &shared.join("models/uncredited_meshy.glb"),
        Some("Meshy AI Exporter"),
        None,
        None,
    );
    write_triangle_glb(
        &shared.join("models/uncredited_cpr.glb"),
        Some("Khronos glTF Blender I/O v4.0"),
        Some("Copyright 2025 ThirdParty Studio"),
        None,
    );
    write_triangle_glb(
        &shared.join("models/uncredited_extras.glb"),
        Some("Khronos glTF Blender I/O v4.0"),
        None,
        Some(
            serde_json::json!({"source": "https://sketchfab.com/3d-models/123", "author": "Someone"}),
        ),
    );
    write_png(
        &shared.join("sprites/uncredited.png"),
        &[("Copyright", "External Painter")],
    );

    // 1. Valid manifest with explicit `[assets] licenses`: passes check, warns on uncredited outside files.
    let manifest_ok = r#"version = 1

[assets]
licenses = ["CC0-1.0", "CC-BY-4.0"]

[models.door]
file = "models/door.glb"
[models.door.origin]
kind = "downloaded"
author = "Kay Lousberg"
source = "https://www.kaylousberg.com"
license = "CC0-1.0"

[models.arch]
file = "models/arch.glb"
[models.arch.origin]
kind = "downloaded"
author = "Kay Lousberg"
source = "https://www.kaylousberg.com"
license = "CC0-1.0"

[models.statue]
file = "models/statue.glb"
[models.statue.origin]
kind = "generated"
author = "Art Team"
tool = "Meshy 4"
date = "2026-12-30"
plan = "paid"
prompt = "stone statue"
source = "https://meshy.ai/jobs/1"
license = "CC-BY-4.0"
inputs = ["ref.png — original sketch"]

[models.own]
file = "models/own.glb"
[models.own.origin]
kind = "original"
author = "Internal"

[models.uncredited_meshy]
file = "models/uncredited_meshy.glb"

[models.uncredited_cpr]
file = "models/uncredited_cpr.glb"

[models.uncredited_extras]
file = "models/uncredited_extras.glb"

[sprites.uncredited]
file = "sprites/uncredited.png"
formats = { n64 = "CI4" }
"#;
    std::fs::write(proj.join("assets/manifest.toml"), manifest_ok).unwrap();

    // `assets credits --out CREDITS.md --json`
    let o = xtask(&[
        "assets",
        "credits",
        "--out",
        "CREDITS.md",
        "--json",
        "--project",
        p,
    ]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let doc = json(&o);
    assert_eq!(doc["asset_count"], 3, "{doc:#}");
    let groups = doc["groups"].as_array().unwrap();
    assert_eq!(
        groups.len(),
        2,
        "door+arch grouped together, statue separate: {doc:#}"
    );
    let md = std::fs::read_to_string(proj.join("CREDITS.md")).unwrap();
    assert!(!md.contains('\r'), "CREDITS.md must use LF line endings");
    assert_eq!(md.matches("models/door").count(), 1, "{md}");
    assert_eq!(md.matches("models/arch").count(), 1, "{md}");
    assert_eq!(md.matches("models/statue").count(), 1, "{md}");
    assert!(
        !md.contains("models/own"),
        "original asset must not appear in credits: {md}"
    );
    // Deterministic across runs.
    let o2 = xtask(&["assets", "credits", "--project", p]);
    assert!(o2.status.success());
    assert_eq!(text(&o2.stdout), md);

    // `assets check --json`: passes (0 errors), warns on the 4 uncredited outside assets,
    // and never warns on `models/own` (or `door`/`arch`/`statue`).
    let o = xtask(&["assets", "check", "--json", "--project", p]);
    assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
    let doc = json(&o);
    assert_eq!(doc["ok"], true);
    assert_eq!(doc["origin_errors"].as_array().unwrap().len(), 0);
    let warns: Vec<String> = doc["origin_warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["message"].as_str().unwrap().to_string())
        .collect();
    assert!(
        warns
            .iter()
            .any(|w| w.contains("models/uncredited_meshy") && w.contains("Meshy AI Exporter")),
        "{warns:?}"
    );
    assert!(
        warns
            .iter()
            .any(|w| w.contains("models/uncredited_cpr") && w.contains("ThirdParty Studio")),
        "{warns:?}"
    );
    assert!(
        warns
            .iter()
            .any(|w| w.contains("models/uncredited_extras") && w.contains("sketchfab")),
        "{warns:?}"
    );
    assert!(
        warns
            .iter()
            .any(|w| w.contains("sprites/uncredited") && w.contains("External Painter")),
        "{warns:?}"
    );
    assert!(!warns.iter().any(|w| w.contains("models/own")), "{warns:?}");

    // 2. License off `[assets] licenses` FAILS naming the asset and license.
    let manifest_bad_lic = r#"version = 1

[assets]
licenses = ["CC0-1.0"]

[models.door]
file = "models/door.glb"
[models.door.origin]
kind = "downloaded"
author = "Someone"
source = "https://example.com"
license = "CC-BY-NC-4.0"
"#;
    std::fs::write(proj.join("assets/manifest.toml"), manifest_bad_lic).unwrap();
    let o = xtask(&["assets", "check", "--project", p]);
    assert!(!o.status.success(), "disallowed license must fail");
    let err = text(&o.stderr);
    assert!(
        err.contains("models/door") && err.contains("CC-BY-NC-4.0"),
        "failure must name asset and license: {err}"
    );

    // 3. Missing `[assets] licenses`: sensible default applies and only WARNS.
    let manifest_default_warn = r#"version = 1

[models.door]
file = "models/door.glb"
[models.door.origin]
kind = "downloaded"
author = "Someone"
source = "https://example.com"
license = "CC-BY-NC-4.0"
"#;
    std::fs::write(proj.join("assets/manifest.toml"), manifest_default_warn).unwrap();
    let o = xtask(&["assets", "check", "--json", "--project", p]);
    assert!(
        o.status.success(),
        "without [assets] licenses, off-default license should only warn: {}",
        text(&o.stderr)
    );
    let doc = json(&o);
    assert_eq!(doc["origin_errors"].as_array().unwrap().len(), 0);
    assert!(
        doc["origin_warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["asset"] == "models/door"
                && w["message"].as_str().unwrap().contains("CC-BY-NC-4.0")),
        "{doc:#}"
    );

    // 4. Downloaded/generated without license or source FAILS naming the asset.
    let manifest_missing = r#"version = 1

[assets]
licenses = ["CC0-1.0"]

[models.door]
file = "models/door.glb"
[models.door.origin]
kind = "downloaded"
author = "Someone"

[models.statue]
file = "models/statue.glb"
[models.statue.origin]
kind = "generated"
tool = "Meshy"
"#;
    std::fs::write(proj.join("assets/manifest.toml"), manifest_missing).unwrap();
    let o = xtask(&["assets", "check", "--json", "--project", p]);
    assert!(!o.status.success());
    let doc = json(&o);
    let errs: Vec<String> = doc["origin_errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["message"].as_str().unwrap().to_string())
        .collect();
    assert!(
        errs.iter()
            .any(|e| e.contains("models/door") && e.contains("origin.license")),
        "{errs:?}"
    );
    assert!(
        errs.iter()
            .any(|e| e.contains("models/door") && e.contains("origin.source")),
        "{errs:?}"
    );
    assert!(
        errs.iter()
            .any(|e| e.contains("models/statue") && e.contains("origin.license")),
        "{errs:?}"
    );
    assert!(
        errs.iter()
            .any(|e| e.contains("models/statue") && e.contains("origin.source")),
        "{errs:?}"
    );
}

/// Every outside asset the repository's own manifests declare has a valid
/// origin, nothing else looks like it is from outside, and the credits have
/// each one once. (Solid Eleven is an example, not a project with a
/// `trino.toml`: asked through the library.)
#[test]
fn repository_outside_assets_have_origins_and_credits() {
    for (dir, expected) in [
        (
            "",
            // The story's narration is synthesized speech (issue #380).
            &[
                "fonts/i18n",
                "models/c64_door",
                "sounds/story_p1",
                "sounds/story_p1_pt",
                "sounds/story_p2",
                "sounds/story_p2_pt",
                "sounds/story_p3",
                "sounds/story_p3_pt",
                "sprites/decal_marks",
                "sprites/decal_marks_n",
                "sprites/street_brick",
                "sprites/street_brick_n",
                "sprites/street_brick_orm",
                "sprites/street_cobbles",
                "sprites/street_cobbles_n",
                "sprites/street_cobbles_orm",
                "sprites/street_grass",
                "sprites/street_low_lower",
                "sprites/street_low_tiles",
                "sprites/street_low_upper",
                "sprites/street_low_white",
                "sprites/street_planks",
                "sprites/street_planks_n",
                "sprites/street_planks_orm",
                "sprites/street_plaster",
                "sprites/street_plaster_n",
                "sprites/street_plaster_orm",
                "sprites/street_stone",
                "sprites/street_stone_h",
                "sprites/street_stone_n",
                "sprites/street_stone_orm",
                "sprites/street_tiles",
                "sprites/street_tiles_n",
                "sprites/street_tiles_orm",
                "sprites/street_timber",
                "sprites/street_timber_n",
                "sprites/street_timber_orm",
            ][..],
        ),
        (
            "examples/solid-eleven",
            &["fonts/se_big", "fonts/se_huge", "fonts/se_ui"][..],
        ),
    ] {
        let project = root().join(dir);
        let manifest =
            trino_asset_pipeline::Manifest::load(&project.join("assets/manifest.toml")).unwrap();
        let report = check_origins(&project, &manifest);
        assert!(report.explicit_policy, "{dir}: no `[assets] licenses`");
        assert!(report.errors.is_empty(), "{dir}: {:?}", report.errors);
        assert!(report.warnings.is_empty(), "{dir}: {:?}", report.warnings);

        let credits = Credits::from_manifest(&manifest);
        let mut listed: Vec<&str> = credits
            .groups
            .iter()
            .flat_map(|g| &g.assets)
            .map(|a| a.logical.as_str())
            .collect();
        listed.sort_unstable();
        assert_eq!(listed, expected, "{dir}");
    }
    // Not vacuous: without its origin the font is seen as an outside one.
    let text = std::fs::read_to_string(root().join("assets/manifest.toml")).unwrap();
    let table = text.find("[fonts.i18n.origin]").unwrap();
    let end = table + 1 + text[table + 1..].find("\n[").unwrap();
    let bare = format!("{}{}", &text[..table], &text[end..]);
    let manifest =
        trino_asset_pipeline::Manifest::parse(&root().join("assets/manifest.toml"), &bare).unwrap();
    let report = check_origins(&root(), &manifest);
    assert!(
        report.warnings.iter().any(|w| w.asset == "fonts/i18n"),
        "{:?}",
        report.warnings
    );
}

/// `package pc` writes `CREDITS.md` beside the game when the manifest has an
/// outside origin, and omits it when the manifest has none.
#[cfg(target_os = "linux")]
#[test]
fn package_pc_includes_credits_only_when_manifest_has_outside_origin() {
    use std::os::unix::fs::PermissionsExt;

    let run_case = |with_origin: bool| -> Option<String> {
        let tmp = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let dir = tmp.path();
        std::fs::write(
            dir.join("trino.toml"),
            "[project]\nname = \"g\"\ntitle = \"G\"\nplatforms = [\"pc\"]\n",
        )
        .unwrap();
        write_png(&dir.join("assets/shared/logo.png"), &[]);
        let manifest = if with_origin {
            "version = 1\n[sprites.logo]\nfile = \"logo.png\"\n\
             [sprites.logo.origin]\nkind = \"downloaded\"\nauthor = \"Kenney\"\n\
             source = \"https://kenney.nl\"\nlicense = \"CC0-1.0\"\n"
        } else {
            "version = 1\n[sprites.logo]\nfile = \"logo.png\"\n"
        };
        std::fs::write(dir.join("assets/manifest.toml"), manifest).unwrap();

        let target = dir.join("target");
        std::fs::create_dir_all(dir.join("tools")).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        let cargo_script = format!(
            "#!/bin/sh\ncase \"$1\" in\n\
             metadata) echo '{{\"packages\":[{{\"name\":\"g-pc\",\"version\":\"1.0.0\",\"features\":{{}},\"targets\":[{{\"kind\":[\"bin\"],\"name\":\"g\"}}]}}],\"target_directory\":\"{}\"}}' ;;\n\
             rustc) mkdir -p \"{}/dist\"; echo exe > \"{}/dist/g\" ;;\n\
             esac\n",
            target.display(),
            target.display(),
            target.display()
        );
        let cargo = dir.join("tools/cargo");
        std::fs::write(&cargo, cargo_script).unwrap();
        std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();

        let _o = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["package", "pc", "--json", "--project"])
            .arg(dir)
            .env("CARGO", &cargo)
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("TRINO_PROJECT")
            .output()
            .expect("spawn xtask");

        let credits_path = dir.join("target/package/linux/game/g/CREDITS.md");
        std::fs::read_to_string(credits_path).ok()
    };

    assert_eq!(run_case(false), None, "no outside origin => no CREDITS.md");
    let credits = run_case(true).expect("outside origin => CREDITS.md beside the game");
    assert!(
        credits.contains("Kenney")
            && credits.contains("CC0-1.0")
            && credits.contains("sprites/logo"),
        "{credits}"
    );
}
