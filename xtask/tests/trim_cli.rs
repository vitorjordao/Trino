//! Trim sheets (issue #369, ADR 0125): `cargo xtask trim check|template` and
//! the strip checks of `model inspect`, through the real commands.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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

fn said(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {}", said(o)))
}

fn errors(v: &serde_json::Value) -> Vec<String> {
    let list = v["errors"].as_array().expect("errors");
    list.iter()
        .map(|e| e.as_str().unwrap().to_string())
        .collect()
}

/// A folder of this test's own under `target/`.
fn scratch(name: &str) -> PathBuf {
    let dir = root().join("target/test-projects").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The report's layout of this name.
fn layout<'a>(report: &'a serde_json::Value, name: &str) -> &'a serde_json::Value {
    let all = report["layouts"].as_array().unwrap();
    all.iter().find(|l| l["name"] == name).unwrap()
}

#[test]
fn the_shipped_layout_passes_on_every_platform() {
    for platform in ["pc", "web", "3ds", "n64"] {
        let o = xtask(&["trim", "check", "--platform", platform, "--json"]);
        assert!(o.status.success(), "{platform}: {}", said(&o));
        let v = json(&o);
        assert_eq!(v["ok"], true, "{v}");
        let layout = layout(&v, "doorway");
        assert_eq!(layout["maps"], serde_json::json!(["normal"]));
        let sheets = layout["sheets"].as_array().unwrap();
        assert_eq!(sheets.len(), 3, "{v}");
        assert!(
            sheets
                .iter()
                .any(|s| s["sheet"] == "sprites/street_dressed"),
            "{v}"
        );
        // Every strip of every layout survives, the consoles' small sheets
        // included.
        for layout in v["layouts"].as_array().unwrap() {
            for sheet in layout["sheets"].as_array().unwrap() {
                for strip in sheet["strips"].as_array().unwrap() {
                    assert_eq!(strip["survives"], true, "{platform}: {strip}");
                }
            }
        }
        if platform == "n64" {
            assert_eq!(sheets[0]["width"], 64);
            assert_eq!(sheets[0]["format"], "CI4");
            assert!(sheets[0]["bytes"].as_u64().unwrap() <= 4096);
        }
    }
}

#[test]
fn the_bleed_of_each_strip_comes_with_a_distance() {
    let v = json(&xtask(&["trim", "check", "--json"]));
    let strips = layout(&v, "doorway")["sheets"][0]["strips"]
        .as_array()
        .unwrap();
    let of = |name: &str| strips.iter().find(|s| s["name"] == name).unwrap();
    // Padding 8: level floor(log2 8) + 2 = 5; padding 4: level 4.
    assert_eq!(of("cornice")["bleed_mip"], 5);
    assert_eq!(of("bevel")["bleed_mip"], 4);
    // 2^L * 1080 / (2 tan 30 * 256) metres, trilinear from the level below.
    let at = |level: i32| 2f64.powi(level) * 1080.0 / (2.0 * 30f64.to_radians().tan() * 256.0);
    for (strip, level) in [("cornice", 5), ("bevel", 4)] {
        let from = of(strip)["bleed_from_m"].as_f64().unwrap();
        let full = of(strip)["bleed_full_m"].as_f64().unwrap();
        assert!((from - at(level - 1)).abs() < 0.05, "{strip}: {from}");
        assert!((full - at(level)).abs() < 0.05, "{strip}: {full}");
    }
}

#[test]
fn a_broken_layout_is_named_strip_by_strip() {
    let dir = scratch("trim-broken");
    std::fs::create_dir_all(dir.join("assets/trims")).unwrap();
    std::fs::write(
        dir.join("assets/manifest.toml"),
        "version = 1\n[sprites.sheet]\nfile = \"sheet.png\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("assets/shared")).unwrap();
    let flat = vec![128u8; 64 * 64 * 4];
    trino_asset_pipeline::trim::write_png(&dir.join("assets/shared/sheet.png"), 64, 64, &flat)
        .unwrap();
    std::fs::write(
        dir.join("assets/trims/bad.trim.ron"),
        r#"(size: (64, 64), density: 64,
            strips: [(name: "top", y: 0, h: 32, pad: 4), (name: "low", y: 30, h: 32, pad: 4)],
            sheets: ["sprites/sheet"])"#,
    )
    .unwrap();
    let o = xtask(&["trim", "check", "--dir", dir.to_str().unwrap(), "--json"]);
    assert!(!o.status.success());
    let all = errors(&json(&o)).join("\n");
    for want in ["`low`", "`top`", "overlap", "multiples of 4", "bad"] {
        assert!(all.contains(want), "no {want}: {all}");
    }
    let o = xtask(&["trim", "check", "--platform", "gamecube"]);
    assert!(!o.status.success() && said(&o).contains("--platform needs"));
}

#[test]
fn the_template_is_a_picture_of_the_layouts_size() {
    let out = scratch("trim-template").join("guide.png");
    let o = xtask(&[
        "trim",
        "template",
        "doorway",
        "--out",
        out.to_str().unwrap(),
    ]);
    assert!(o.status.success(), "{}", said(&o));
    let (w, h, px) = trino_runner_pc::golden::read_png(&out).unwrap();
    assert_eq!((w, h), (512, 512));
    // Two strips are two colors.
    let at = |y: u32| px[((y * w + 300) * 4) as usize..][..3].to_vec();
    assert_ne!(at(30), at(160));
    let o = xtask(&["trim", "template", "nope", "--out", out.to_str().unwrap()]);
    assert!(
        !o.status.success() && said(&o).contains("doorway"),
        "{}",
        said(&o)
    );
}

/// A `.glb` of quads, each four corners and their UVs.
/// A quad of a fixture: its corners in metres and their UVs.
type Quad = ([[f32; 3]; 4], [[f32; 2]; 4]);

fn write_quads(path: &Path, quads: &[Quad]) {
    let mut bin = Vec::new();
    let n = quads.len() * 4;
    for (corners, _) in quads {
        for v in corners.iter().flatten() {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    for (_, uvs) in quads {
        for v in uvs.iter().flatten() {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    // Every face looks +Z.
    for _ in 0..n {
        for v in [0.0f32, 0.0, 1.0] {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    for q in 0..quads.len() as u16 {
        for i in [0u16, 1, 2, 0, 2, 3] {
            bin.extend_from_slice(&(q * 4 + i).to_le_bytes());
        }
    }
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for (corners, _) in quads {
        for c in corners {
            for k in 0..3 {
                lo[k] = lo[k].min(c[k]);
                hi[k] = hi[k].max(c[k]);
            }
        }
    }
    let indices = quads.len() * 6;
    let mut json = serde_json::json!({
        "asset": {"version": "2.0"},
        "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "TEXCOORD_0": 1, "NORMAL": 3}, "indices": 2}]}],
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": n * 12},
            {"buffer": 0, "byteOffset": n * 12, "byteLength": n * 8},
            {"buffer": 0, "byteOffset": n * 32, "byteLength": indices * 2},
            {"buffer": 0, "byteOffset": n * 20, "byteLength": n * 12},
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": n, "type": "VEC3", "min": lo, "max": hi},
            {"bufferView": 1, "componentType": 5126, "count": n, "type": "VEC2"},
            {"bufferView": 2, "componentType": 5123, "count": indices, "type": "SCALAR"},
            {"bufferView": 3, "componentType": 5126, "count": n, "type": "VEC3"},
        ],
    })
    .to_string()
    .into_bytes();
    while json.len() % 4 != 0 {
        json.push(b' ');
    }
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let mut glb = Vec::new();
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&((28 + json.len() + bin.len()) as u32).to_le_bytes());
    for (kind, body) in [(b"JSON", &json), (b"BIN\0", &bin)] {
        glb.extend_from_slice(&(body.len() as u32).to_le_bytes());
        glb.extend_from_slice(kind);
        glb.extend_from_slice(body);
    }
    std::fs::write(path, glb).unwrap();
}

/// A 1 m face of the doorway layout between the pixel rows `top..bottom`, at
/// the layout's density.
fn face(x: f32, top: f32, bottom: f32) -> ([[f32; 3]; 4], [[f32; 2]; 4]) {
    let h = (bottom - top) / 256.0;
    let (v0, v1) = (top / 512.0, bottom / 512.0);
    (
        [
            [x, 0.0, 0.0],
            [x + 1.0, 0.0, 0.0],
            [x + 1.0, h, 0.0],
            [x, h, 0.0],
        ],
        [[0.0, v1], [0.5, v1], [0.5, v0], [0.0, v0]],
    )
}

#[test]
fn model_inspect_names_a_face_that_left_its_strip() {
    let dir = scratch("trim-inspect");
    let inspect = |name: &str, quads: &[Quad]| {
        let path = dir.join(name);
        write_quads(&path, quads);
        let o = xtask(&[
            "model",
            "inspect",
            path.to_str().unwrap(),
            "--trim",
            "doorway",
            "--json",
        ]);
        (o.status.success(), json(&o))
    };
    // The cornice's used rows and the beam's.
    let (ok, v) = inspect(
        "clean.glb",
        &[face(0.0, 8.0, 120.0), face(2.0, 136.0, 248.0)],
    );
    assert!(ok, "{v}");
    let trim = &v["trim"][0];
    assert_eq!(trim["layout"], "doorway");
    assert_eq!(trim["issues"], serde_json::json!([]), "{v}");
    assert_eq!(
        (&trim["strips"]["cornice"], &trim["strips"]["beam"]),
        (&2.into(), &2.into())
    );
    // The second face slid 64 rows up: across the cornice and the beam.
    let (ok, v) = inspect(
        "moved.glb",
        &[face(0.0, 8.0, 120.0), face(2.0, 72.0, 184.0)],
    );
    assert!(!ok, "{v}");
    let all = errors(&v);
    let named: Vec<&String> = all
        .iter()
        .filter(|e| e.contains("`cornice`") && e.contains("`beam`"))
        .collect();
    assert_eq!(named.len(), 2, "{all:?}");
    assert!(
        named[0].contains(": face 2 ") && named[1].contains(": face 3 "),
        "{all:?}"
    );
    // In the padding of its own strip.
    let (ok, v) = inspect("padding.glb", &[face(0.0, 0.0, 112.0)]);
    assert!(
        !ok && errors(&v)[0].contains("padding of strip `cornice`"),
        "{v}"
    );
}

#[test]
fn the_doorway_passes_the_gate() {
    let o = xtask(&["model", "inspect", "models/trim_doorway", "--json"]);
    assert!(o.status.success(), "{}", said(&o));
    let v = json(&o);
    let trim = &v["trim"][0];
    assert_eq!(trim["layout"], "doorway", "{v}");
    assert_eq!(trim["issues"], serde_json::json!([]), "{v}");
    // Every strip of the layout is on the doorway.
    let strips = trim["strips"].as_object().unwrap();
    assert!(
        strips.len() == 6 && strips.values().all(|n| n.as_u64().unwrap() > 0),
        "{v}"
    );
}

/// A sheet that ramps from dark to light along itself does not tile; one
/// with a joint on its edge does.
#[test]
fn a_sheet_whose_sides_do_not_meet_is_an_error() {
    let dir = scratch("trim-seam");
    std::fs::create_dir_all(dir.join("assets/trims")).unwrap();
    std::fs::create_dir_all(dir.join("assets/shared")).unwrap();
    std::fs::write(
        dir.join("assets/manifest.toml"),
        "version = 1\n[sprites.ramp]\nfile = \"ramp.png\"\nmipmaps = true\n\
         [sprites.joint]\nfile = \"joint.png\"\nmipmaps = true\n",
    )
    .unwrap();
    let paint = |name: &str, gray: &dyn Fn(u32) -> u8| {
        let mut px = Vec::new();
        for _ in 0..64 {
            for x in 0..64 {
                px.extend_from_slice(&[gray(x), gray(x), gray(x), 255]);
            }
        }
        let path = dir.join("assets/shared").join(name);
        trino_asset_pipeline::trim::write_png(&path, 64, 64, &px).unwrap();
    };
    paint("ramp.png", &|x| (x * 4) as u8);
    // Joints at 0 and 32: the one on the edge is like the one inside.
    paint("joint.png", &|x| {
        if matches!(x % 32, 0 | 31) { 20 } else { 200 }
    });
    std::fs::write(
        dir.join("assets/trims/seam.trim.ron"),
        r#"(size: (64, 64), density: 64, strips: [(name: "a", y: 0, h: 64, pad: 4)],
            sheets: ["sprites/ramp", "sprites/joint"])"#,
    )
    .unwrap();
    let o = xtask(&["trim", "check", "--dir", dir.to_str().unwrap(), "--json"]);
    let all = errors(&json(&o));
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(
        all[0].contains("`sprites/ramp` does not tile sideways on strip `a`"),
        "{all:?}"
    );
}

/// A layout with maps passes as one without, once each map sprite says what
/// it is.
#[test]
fn a_map_sprite_says_its_kind() {
    let dir = scratch("trim-kinds");
    std::fs::create_dir_all(dir.join("assets/trims")).unwrap();
    std::fs::create_dir_all(dir.join("assets/shared")).unwrap();
    let px = [128u8, 128, 255, 255].repeat(64 * 64);
    for name in ["sheet", "sheet_n", "sheet_orm"] {
        let path = dir.join(format!("assets/shared/{name}.png"));
        trino_asset_pipeline::trim::write_png(&path, 64, 64, &px).unwrap();
    }
    std::fs::write(
        dir.join("assets/trims/kit.trim.ron"),
        r#"(size: (64, 64), density: 64, maps: [normal, orm],
            strips: [(name: "a", y: 0, h: 64, pad: 4)],
            sheets: [(color: "sprites/sheet", normal: "sprites/sheet_n", orm: "sprites/sheet_orm")])"#,
    )
    .unwrap();
    let check = |normal: &str, orm: &str| {
        std::fs::write(
            dir.join("assets/manifest.toml"),
            format!(
                "version = 1\n[sprites.sheet]\nfile = \"sheet.png\"\nmipmaps = true\n\
                 [sprites.sheet_n]\nfile = \"sheet_n.png\"\n{normal}\
                 [sprites.sheet_orm]\nfile = \"sheet_orm.png\"\n{orm}"
            ),
        )
        .unwrap();
        xtask(&["trim", "check", "--dir", dir.to_str().unwrap(), "--json"])
    };
    let o = check("kind = \"normal\"\n", "kind = \"orm\"\n");
    assert!(o.status.success(), "{}", said(&o));
    let o = check("mipmaps = true\n", "kind = \"orm\"\n");
    assert!(!o.status.success());
    let all = errors(&json(&o));
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(
        all[0].contains("sprites/sheet_n` is the layout's normal map"),
        "{all:?}"
    );
}

/// A model whose sheet comes from a material alone is judged too, whether a
/// scene draws it or a prefab holds it.
#[test]
fn trim_check_follows_the_materials_of_scenes_and_prefabs() {
    let dir = scratch("trim-materials");
    for sub in [
        "assets/trims",
        "assets/shared",
        "assets/materials",
        "scenes",
        "prefabs",
    ] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    std::fs::write(
        dir.join("assets/manifest.toml"),
        "version = 1\n[sprites.sheet]\nfile = \"sheet.png\"\nmipmaps = true\n\
         [models.wall]\nfile = \"wall.glb\"\n",
    )
    .unwrap();
    let flat = vec![128u8; 512 * 512 * 4];
    trino_asset_pipeline::trim::write_png(&dir.join("assets/shared/sheet.png"), 512, 512, &flat)
        .unwrap();
    // A face on rows 8..120, where this layout's `top` strip no longer is.
    write_quads(
        &dir.join("assets/shared/wall.glb"),
        &[face(0.0, 8.0, 120.0)],
    );
    std::fs::write(
        dir.join("assets/trims/kit.trim.ron"),
        r#"(size: (512, 512), density: 256,
            strips: [(name: "top", y: 0, h: 64, pad: 8), (name: "low", y: 64, h: 128, pad: 8)],
            sheets: ["sprites/sheet"])"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("assets/materials/kit.material.ron"),
        "(version: 1, texture: Some(\"sprites/sheet\"))",
    )
    .unwrap();
    let check = || xtask(&["trim", "check", "--dir", dir.to_str().unwrap(), "--json"]);
    // Nothing wears the sheet: there is nothing to judge.
    let o = check();
    assert!(o.status.success(), "{}", said(&o));

    let wall = r#"model: Some((path: "models/wall", material: Some("materials/kit")))"#;
    let files = [
        (
            "scenes/a.scene.ron",
            format!(r#"(version: 17, name: "a", entities: [(name: "w", {wall})])"#),
        ),
        (
            "prefabs/w.prefab.ron",
            format!(r#"(version: 1, root: (name: "w", {wall}))"#),
        ),
    ];
    for (file, text) in files {
        let file = dir.join(file);
        std::fs::write(&file, text).unwrap();
        let o = check();
        assert!(!o.status.success(), "{}", said(&o));
        let all = errors(&json(&o)).join("\n");
        for want in ["models/wall (materials/kit)", "`top`", "`low`", ": face 0 "] {
            assert!(all.contains(want), "no {want}: {all}");
        }
        std::fs::remove_file(file).unwrap();
    }
}

/// A smaller Web sheet's strips share its 4x4 blocks like a console's.
#[test]
fn a_half_size_web_sheet_keeps_strips_on_blocks() {
    let dir = scratch("trim-web-blocks");
    for sub in ["assets/trims", "assets/shared", "assets/web"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    std::fs::write(
        dir.join("assets/manifest.toml"),
        "version = 1\n[sprites.sheet]\nfile = \"sheet.png\"\nmipmaps = true\n",
    )
    .unwrap();
    for (folder, side) in [("shared", 64), ("web", 32)] {
        let flat = vec![128u8; side * side * 4];
        let path = dir.join(format!("assets/{folder}/sheet.png"));
        trino_asset_pipeline::trim::write_png(&path, side as u32, side as u32, &flat).unwrap();
    }
    std::fs::write(
        dir.join("assets/trims/kit.trim.ron"),
        r#"(size: (64, 64), density: 64,
            strips: [(name: "a", y: 0, h: 12, pad: 0), (name: "b", y: 12, h: 52, pad: 4)],
            sheets: ["sprites/sheet"])"#,
    )
    .unwrap();
    let o = xtask(&[
        "trim",
        "check",
        "--dir",
        dir.to_str().unwrap(),
        "--platform",
        "web",
        "--json",
    ]);
    assert!(said(&o).contains("shares a 4x4 block"), "{}", said(&o));
}

/// A strip moved after the models were made is seen by `trim check`, and a
/// layout nothing can read stops `model inspect` too.
#[test]
fn trim_check_judges_the_manifests_models() {
    let v = json(&xtask(&["trim", "check", "--json"]));
    let models = v["models"].as_array().expect("models");
    let door = models.iter().find(|m| m["model"] == "models/trim_doorway");
    assert_eq!(door.map(|m| m["findings"].clone()), Some(0.into()), "{v}");
    assert_eq!(v["bleed_view"], "head-on");

    let dir = scratch("trim-models");
    std::fs::create_dir_all(dir.join("assets/trims")).unwrap();
    std::fs::create_dir_all(dir.join("assets/shared")).unwrap();
    std::fs::write(
        dir.join("assets/manifest.toml"),
        "version = 1\n[sprites.sheet]\nfile = \"sheet.png\"\nmipmaps = true\n\
         [models.wall]\nfile = \"wall.glb\"\ntexture = \"sprites/sheet\"\n",
    )
    .unwrap();
    let flat = vec![128u8; 512 * 512 * 4];
    trino_asset_pipeline::trim::write_png(&dir.join("assets/shared/sheet.png"), 512, 512, &flat)
        .unwrap();
    // A face on rows 8..120, where this layout's `top` strip no longer is.
    write_quads(
        &dir.join("assets/shared/wall.glb"),
        &[face(0.0, 8.0, 120.0)],
    );
    let layout = dir.join("assets/trims/kit.trim.ron");
    std::fs::write(
        &layout,
        r#"(size: (512, 512), density: 256,
            strips: [(name: "top", y: 0, h: 64, pad: 8), (name: "low", y: 64, h: 128, pad: 8)],
            sheets: ["sprites/sheet"])"#,
    )
    .unwrap();
    let o = xtask(&["trim", "check", "--dir", dir.to_str().unwrap(), "--json"]);
    assert!(!o.status.success());
    let all = errors(&json(&o)).join("\n");
    for want in ["models/wall", "`top`", "`low`", ": face 0 "] {
        assert!(all.contains(want), "no {want}: {all}");
    }

    std::fs::write(&layout, "(size: (512, 512)").unwrap();
    std::fs::write(
        dir.join("trino.toml"),
        "[project]\nname = \"kit\"\ntitle = \"Kit\"\nplatforms = [\"pc\"]\n",
    )
    .unwrap();
    let path = dir.join("one.glb");
    write_quads(&path, &[face(0.0, 8.0, 120.0)]);
    let o = xtask(&[
        "model",
        "inspect",
        path.to_str().unwrap(),
        "--project",
        dir.to_str().unwrap(),
        "--json",
    ]);
    let v = json(&o);
    assert!(!o.status.success(), "{v}");
    assert!(errors(&v).join("\n").contains("kit.trim.ron"), "{v}");
}
