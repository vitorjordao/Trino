//! `cargo xtask texture inspect` through the real binary: the engine's own
//! self-test cards (one per 3DS format) and the usage on bad invocations.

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

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn inspect_reports_format_bytes_psnr_and_memory_per_platform() {
    let o = xtask(&["texture", "inspect", "sprites/selftest_fmt_etc1", "--json"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let doc: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(doc["texture"], "sprites/selftest_fmt_etc1");
    let platforms = doc["platforms"].as_array().unwrap();
    let find = |key: &str| {
        platforms
            .iter()
            .find(|p| p["platform"] == key)
            .unwrap_or_else(|| panic!("{key} missing"))
    };
    // The PC is `auto`: flat 16x16 quadrants are lossless in BC1.
    let pc = find("pc");
    assert_eq!(pc["format"], "BC1");
    assert_eq!(pc["bytes"], 32 * 32 / 2);
    assert_eq!(pc["lossless"], true);
    assert_eq!(pc["auto"], true);
    assert_eq!(pc["memory"], "VRAM");
    let measured: Vec<&str> = pc["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["format"].as_str().unwrap())
        .collect();
    assert_eq!(measured, ["BC1", "BC3", "BC7", "RGBA8"]);
    assert!(
        pc["reason"]
            .as_str()
            .unwrap()
            .starts_with("auto (opaque color")
    );
    let n64 = find("n64");
    assert_eq!(n64["format"], "RGBA5551");
    assert_eq!(n64["memory"], "TMEM");
    assert_eq!(n64["memory_bytes"], 2048);
    assert_eq!(n64["memory_percent"], 50.0);
    let n3ds = find("3ds");
    assert_eq!(n3ds["format"], "ETC1");
    assert_eq!(
        (n3ds["auto"].as_bool(), n3ds["reason"].as_str()),
        (Some(false), Some("declared"))
    );
    assert_eq!(n3ds["bytes"], 32 * 32 / 2, "4 bits a texel");
    assert_eq!(n3ds["memory_budget"], 6 * 1024 * 1024);
    // Solid 16×16 quadrants: ETC1 keeps them almost exactly.
    assert!(n3ds["psnr"].as_f64().unwrap() > 40.0, "{n3ds}");

    // One platform, as text.
    let o = xtask(&[
        "texture",
        "inspect",
        "sprites/selftest_fmt_a8",
        "--platform",
        "3ds",
    ]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let out = text(&o.stdout);
    assert!(out.contains("3ds  A8") && out.contains("1024 B"), "{out}");
    assert!(out.contains("why: declared"), "{out}");
    assert!(!out.contains("n64"), "{out}");

    // An `auto` texture lists what it measured.
    let o = xtask(&[
        "texture",
        "inspect",
        "sprites/tex_water",
        "--platform",
        "3ds",
    ]);
    let out = text(&o.stdout);
    assert!(
        out.contains("why: auto (") && out.contains("measured: ETC1 "),
        "{out}"
    );
}

#[test]
fn report_lists_every_texture_biggest_first_with_totals() {
    let o = xtask(&["texture", "report", "--json"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let doc: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let textures = doc["textures"].as_array().unwrap();
    // Every sprite and font atlas, the per-language ones (issue #59) too.
    let manifest =
        trino_asset_pipeline::Manifest::load(&root().join("assets/manifest.toml")).unwrap();
    // (A `palette_only` sprite is no texture of its own, its palette is one,
    // issue #367.)
    let sprites = manifest.sprites.values().filter(|d| !d.palette_only);
    let declared = sprites.count() + manifest.fonts.len() + manifest.palettes.len();
    assert_eq!(textures.len(), declared);
    // Biggest first: the largest platform size never grows down the list.
    let size = |t: &serde_json::Value| {
        t["platforms"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| p["memory_bytes"].as_u64())
            .max()
            .unwrap()
    };
    assert!(textures.windows(2).all(|w| size(&w[0]) >= size(&w[1])));
    // The PC's total is what its textures hold in memory, mips included.
    let held: u64 = textures
        .iter()
        .flat_map(|t| t["platforms"].as_array().unwrap())
        .filter(|p| p["platform"] == "pc")
        .filter_map(|p| p["memory_bytes"].as_u64())
        .sum();
    // The totals: the 3DS takes less linear memory than RGBA8 would, and
    // `auto` picked most of the PC's formats.
    let totals = doc["totals"].as_array().unwrap();
    let t3ds = totals.iter().find(|t| t["platform"] == "3ds").unwrap();
    assert!(
        t3ds["bytes"].as_u64().unwrap() * 2 < t3ds["rgba8_bytes"].as_u64().unwrap(),
        "{t3ds}"
    );
    let tpc = totals.iter().find(|t| t["platform"] == "pc").unwrap();
    assert!(
        tpc["auto"].as_u64().unwrap() * 2 > textures.len() as u64,
        "{tpc}"
    );
    assert_eq!(tpc["memory_bytes"].as_u64(), Some(held), "{tpc}");
    assert_eq!(
        totals.iter().find(|t| t["platform"] == "n64").unwrap()["rgba8_bytes"],
        serde_json::Value::Null
    );

    // Text, one platform.
    let o = xtask(&["texture", "report", "--platform", "3ds"]);
    let out = text(&o.stdout);
    assert!(
        out.contains("textures, biggest first") && out.contains("total 3ds"),
        "{out}"
    );
    assert!(!out.contains(" pc "), "{out}");
}

#[test]
fn bad_texture_invocations_fail_with_the_usage_or_a_reason() {
    let o = xtask(&["texture"]);
    assert!(!o.status.success());
    assert!(text(&o.stderr).contains("texture inspect"));
    assert!(text(&o.stderr).contains("texture report"));
    let o = xtask(&["texture", "report", "--sideways"]);
    assert!(!o.status.success() && text(&o.stderr).contains("unknown argument"));
    let o = xtask(&["texture", "inspect", "sprites/nope"]);
    assert!(!o.status.success());
    assert!(
        text(&o.stderr).contains("not in the manifest"),
        "{}",
        text(&o.stderr)
    );
    let o = xtask(&[
        "texture",
        "inspect",
        "sprites/selftest_fmt_a8",
        "--platform",
        "gc",
    ]);
    assert!(!o.status.success());
    assert!(text(&o.stderr).contains("--platform"));
}

// --- data maps (issue #365, ADR 0121) ----------------------------------------

const SIDE: u32 = 64;

fn write_png(path: &Path, rgba: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let png = trino_asset_pipeline::font::encode_png(SIDE, SIDE, rgba).unwrap();
    std::fs::write(path, png).unwrap();
}

/// Round studs on a plate: every slope there is, both ways.
fn studs() -> Vec<u8> {
    let at = |v: u32| (v % 16) as f32 - 7.5;
    (0..SIDE * SIDE)
        .flat_map(|i| {
            let (x, y) = (at(i % SIDE), at(i / SIDE));
            let h = (1.0 - (x * x + y * y) / 49.0).max(0.0).sqrt();
            let h = (h * 255.0) as u8;
            [h, h, h, 255]
        })
        .collect()
}

fn in_project(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("texture")
        .args(args)
        .current_dir(dir)
        .env_remove("TRINO_PROJECT")
        .output()
        .expect("spawn xtask")
}

fn json(o: &Output) -> serde_json::Value {
    assert!(o.status.success(), "{}", text(&o.stderr));
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {}", text(&o.stdout)))
}

/// A project of a plate with studs: its normal map and its packed map are
/// written by the commands, then declared, inspected and reported.
#[test]
fn a_set_is_made_inspected_and_reported() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let shared = "assets/shared/sprites";
    std::fs::write(
        p.join("trino.toml"),
        "[project]\nname = \"plate\"\ntitle = \"Plate\"\nplatforms = [\"pc\", \"web\", \"n64\"]\n\n\
         [n64]\npackage = \"plate\"\n\n[web]\npackage = \"plate\"\n",
    )
    .unwrap();
    write_png(&p.join(shared).join("plate_h.png"), &studs());
    let gray: Vec<u8> = (0..SIDE * SIDE)
        .flat_map(|_| [150, 150, 150, 255])
        .collect();
    write_png(&p.join(shared).join("plate.png"), &gray);

    let height = format!("{shared}/plate_h.png");
    let normal = format!("{shared}/plate_n.png");
    let make = ["normal-from-height", &height, "--span-mm", "3", "--tile-m"];
    let made = json(&in_project(
        p,
        &[&make[..], &["0.25", "--out", &normal, "--json"]].concat(),
    ));
    assert_eq!((&made["width"], &made["bits"]), (&64.into(), &8.into()));
    let steep = made["steepest_degrees"].as_f64().unwrap();
    // (3 mm go down in about three texels of 3.9 mm.)
    assert!((10.0..20.0).contains(&steep), "{steep}");
    let orm = format!("{shared}/plate_orm.png");
    let o = in_project(
        p,
        &[
            "pack-orm",
            "--occlusion",
            &height,
            "--smoothness",
            "0.7",
            "--metal",
            "1",
            "--out",
            &orm,
        ],
    );
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert!(text(&o.stdout).contains("kind = \"orm\""));
    let packed = trino_asset_pipeline::decode_png(&p.join(&orm)).unwrap();
    assert_eq!((packed.0, packed.1), (SIDE, SIDE));
    let middle = ((8 * SIDE + 8) * 4) as usize;
    let want = [studs()[middle], 77, 255, 255];
    assert_eq!(packed.2[middle..middle + 4], want);

    // The same map with its green upside down, as DirectX tools write it.
    let (_, _, mut flipped) = trino_asset_pipeline::decode_png(&p.join(&normal)).unwrap();
    for t in flipped.as_chunks_mut::<4>().0 {
        t[1] = 255 - t[1];
    }
    write_png(&p.join(shared).join("dx_n.png"), &flipped);
    let entry = |name: &str, kind: &str, more: &str| {
        format!("[sprites.{name}]\nfile = \"sprites/{name}.png\"\nkind = \"{kind}\"\n{more}")
    };
    let manifest = |dx: &str| {
        let all = [
            "version = 1\n".to_string(),
            entry(
                "plate",
                "color",
                "mipmaps = true\nformats = { n64 = \"CI4\" }\n",
            ),
            entry("plate_n", "normal", ""),
            entry("plate_orm", "orm", ""),
            entry("plate_h", "height", ""),
            entry("dx_n", "normal", dx),
        ];
        std::fs::write(p.join("assets/manifest.toml"), all.concat()).unwrap();
    };
    manifest("");

    let doc = json(&in_project(p, &["inspect", "sprites/plate_n", "--json"]));
    let platforms = doc["platforms"].as_array().unwrap();
    let names: Vec<&str> = platforms
        .iter()
        .filter_map(|p| p["platform"].as_str())
        .collect();
    assert_eq!(names, ["pc", "web"], "no console holds a normal map");
    let pc = &platforms[0];
    assert_eq!(pc["kind"], "normal");
    assert_eq!(pc["format"], "BC5");
    // 64, 32, 16, 8, 4: a byte a texel.
    assert_eq!((&pc["bytes"], &pc["levels"]), (&5456.into(), &5.into()));
    assert!(pc["angle_mean"].as_f64().unwrap() <= pc["max_angle_mean"].as_f64().unwrap());
    assert_eq!(pc["looks_flipped"], false);
    assert_eq!(pc["warnings"], serde_json::json!([]));
    assert_eq!(platforms[1]["format"], "KTX2-UASTC");

    // Said on stderr beside the JSON, and gone with the key it names.
    let o = in_project(p, &["inspect", "sprites/dx_n", "--json"]);
    assert_eq!(json(&o)["platforms"][0]["looks_flipped"], true);
    assert!(
        text(&o.stderr).contains("flip_green"),
        "{}",
        text(&o.stderr)
    );
    manifest("flip_green = true\n");
    let o = in_project(p, &["inspect", "sprites/dx_n", "--json"]);
    assert_eq!(json(&o)["platforms"][0]["looks_flipped"], false);
    assert!(!text(&o.stderr).contains("flip_green"));

    let doc = json(&in_project(p, &["report", "--json"]));
    let totals = doc["totals"].as_array().unwrap();
    let of = |platform: &str| totals.iter().find(|t| t["platform"] == platform).unwrap();
    let kinds = &of("pc")["kinds"];
    assert_eq!(kinds["normal"]["textures"], 2);
    assert_eq!(kinds["normal"]["memory_bytes"], 2 * 5456);
    assert_eq!(kinds["orm"]["memory_bytes"], 5456);
    assert_eq!(kinds["height"]["memory_bytes"], 5456 / 2);
    let n64 = of("n64")["kinds"].as_object().unwrap();
    assert_eq!(n64.keys().collect::<Vec<_>>(), ["color"]);
}

#[test]
fn a_map_that_cannot_be_made_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let toml = "[project]\nname = \"p\"\ntitle = \"P\"\nplatforms = [\"pc\"]\n";
    std::fs::write(p.join("trino.toml"), toml).unwrap();
    write_png(&p.join("h.png"), &studs());
    let small = trino_asset_pipeline::font::encode_png(8, 8, &[9; 8 * 8 * 4]).unwrap();
    std::fs::write(p.join("small.png"), small).unwrap();
    let out = ["--out", "x.png"];
    let fails = |args: &[&str], why: &str| {
        let o = in_project(p, &[args, &out[..]].concat());
        assert!(!o.status.success(), "{args:?}");
        assert!(text(&o.stderr).contains(why), "{why}: {}", text(&o.stderr));
        assert!(!p.join("x.png").exists());
    };
    let height = ["normal-from-height", "h.png"];
    fails(&height, "--span-mm is missing");
    let flat = ["--span-mm", "0", "--tile-m", "1"];
    fails(&[&height[..], &flat].concat(), "a number over 0");
    fails(
        &[
            "normal-from-height",
            "no.png",
            "--span-mm",
            "1",
            "--tile-m",
            "1",
        ],
        "no.png",
    );
    fails(&["pack-orm", "--metal", "2"], "a number is 0 to 1");
    let both = ["pack-orm", "--roughness", "0.5", "--smoothness", "0.5"];
    fails(&both, "not both");
    let sizes = ["pack-orm", "--occlusion", "h.png", "--metal", "small.png"];
    fails(&sizes, "one size for the three");
}

/// A wall of two triangles in front of the camera, its texture once over it.
fn write_wall(path: &Path) {
    let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
    let mut bin: Vec<u8> = Vec::new();
    let mut floats = |v: &[f32]| bin.extend(v.iter().flat_map(|f| f.to_le_bytes()));
    for (x, y) in corners {
        floats(&[x, y, 0.0]);
    }
    for _ in corners {
        floats(&[0.0, 0.0, -1.0]);
    }
    for (x, y) in corners {
        floats(&[0.5 + 0.5 * x, 0.5 - 0.5 * y]);
    }
    bin.extend([0u16, 2, 1, 0, 3, 2].iter().flat_map(|i| i.to_le_bytes()));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path.with_extension("bin"), &bin).unwrap();
    let text = r#"{"asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
"nodes": [{"name": "wall", "mesh": 0}], "materials": [{"name": "plate"}],
"meshes": [{"primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2}, "indices": 3, "material": 0}]}],
"buffers": [{"uri": "wall.bin", "byteLength": 140}],
"bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 48}, {"buffer": 0, "byteOffset": 48, "byteLength": 48},
 {"buffer": 0, "byteOffset": 96, "byteLength": 32}, {"buffer": 0, "byteOffset": 128, "byteLength": 12}],
"accessors": [
 {"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3", "min": [-1, -1, 0], "max": [1, 1, 0]},
 {"bufferView": 1, "componentType": 5126, "count": 4, "type": "VEC3"},
 {"bufferView": 2, "componentType": 5126, "count": 4, "type": "VEC2"},
 {"bufferView": 3, "componentType": 5123, "count": 6, "type": "SCALAR"}]}"#;
    std::fs::write(path, text).unwrap();
}

/// What a person is told to look with shows the maps: a material's, a model's
/// own, in `scene shot` and in `access shot`.
#[test]
fn the_shots_draw_the_maps() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    // (Without it the command reads the engine's own scenes.)
    std::fs::write(
        p.join("trino.toml"),
        "[project]\nname = \"maps\"\ntitle = \"Maps\"\nplatforms = [\"pc\"]\n",
    )
    .unwrap();
    let shared = p.join("assets/shared/sprites");
    let gray = [150, 150, 150, 255].repeat((SIDE * SIDE) as usize);
    write_png(&shared.join("plate.png"), &gray);
    // (Leans to one side and the other, in bands.)
    let bands: Vec<u8> = (0..SIDE * SIDE)
        .flat_map(|i| [if i % SIDE / 8 % 2 == 0 { 60 } else { 196 }, 128, 228, 255])
        .collect();
    write_png(&shared.join("plate_n.png"), &bands);
    write_wall(&p.join("assets/shared/models/wall.gltf"));
    std::fs::write(
        p.join("assets/manifest.toml"),
        "version = 1\n\n[sprites.plate]\nfile = \"sprites/plate.png\"\n\n\
         [sprites.plate_n]\nfile = \"sprites/plate_n.png\"\nkind = \"normal\"\n\n\
         [models.wall]\nfile = \"models/wall.gltf\"\ntexture = \"sprites/plate\"\n\n\
         [models.own]\nfile = \"models/wall.gltf\"\ntexture = \"sprites/plate\"\n\
         maps = { plate = { normal = \"sprites/plate_n\" } }\n",
    )
    .unwrap();
    std::fs::create_dir_all(p.join("assets/materials")).unwrap();
    std::fs::write(
        p.join("assets/materials/plate.material.ron"),
        "(version: 1, texture: Some(\"sprites/plate\"), maps: (normal: \"sprites/plate_n\"))",
    )
    .unwrap();
    std::fs::create_dir_all(p.join("scenes")).unwrap();
    let shot = |tool: &str, name: &str, model: &str| {
        let scene = format!("scenes/{name}.scene.ron");
        let text = format!(
            "(version: 3, name: \"{name}\", environment: (camera: (eye: (0.0, 0.0, -2.0), \
             target: (0.0, 0.0, 0.0), fov: 50.0), light: (dir: (0.7, -0.3, 0.6), \
             color: (255, 255, 255), ambient: 0.2, ambient_color: (255, 255, 255))), \
             entities: [(name: \"wall\", model: Some({model}))])"
        );
        std::fs::write(p.join(&scene), text).unwrap();
        let out = p.join(format!("{tool}-{name}.png"));
        let o = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args([tool, "shot", &scene, "--size", "160x90", "--out"])
            .arg(&out)
            .current_dir(p)
            .env_remove("TRINO_PROJECT")
            .output()
            .expect("spawn xtask");
        let said = text_of(&o);
        if !o.status.success() && said.contains("no GPU") {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{said}");
            return None;
        }
        assert!(o.status.success(), "{said}");
        Some(trino_runner_pc::golden::read_png(&out).unwrap().2)
    };
    for tool in ["scene", "access"] {
        let Some(bare) = shot(tool, "bare", "(path: \"models/wall\")") else {
            return;
        };
        let material = "(path: \"models/wall\", material: Some(\"materials/plate\"))";
        for (name, model) in [("material", material), ("own", "(path: \"models/own\")")] {
            let mapped = shot(tool, name, model).unwrap();
            let moved = bare
                .iter()
                .zip(&mapped)
                .filter(|(a, b)| a.abs_diff(**b) > 8);
            let share = moved.count() as f32 / bare.len() as f32;
            assert!(share > 0.2, "{tool} shot, {name}: {share} of it moved");
        }
    }
}

fn text_of(o: &Output) -> String {
    format!("{}{}", text(&o.stdout), text(&o.stderr))
}
