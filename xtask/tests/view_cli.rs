//! `cargo xtask scene shot --view <view> --probe x,y --json` (issue #362, ADR
//! 0119) through the real binary with no display: every view of a small
//! project, its values against the scene's own numbers.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use trino_core::DebugView;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn xtask(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .current_dir(dir)
        .env_remove("TRINO_PROJECT")
        .env_remove("TRINO_VIEW")
        // (No display: what a machine of CI's has.)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .expect("spawn xtask")
}

fn said(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// A shot needs a GPU: skip without one, unless `TRINO_REQUIRE_GPU` is set.
fn gpu_missing(o: &Output) -> bool {
    let missing = !o.status.success() && said(o).contains("no GPU");
    assert!(
        !missing || std::env::var("TRINO_REQUIRE_GPU").is_err(),
        "{}",
        said(o)
    );
    missing
}

/// A box of 2 m whose front face is 4 m ahead of the camera, drawn by its
/// first lighter mesh, in a material with a shine.
fn project(name: &str) -> PathBuf {
    let dir = root().join("target/test-projects").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    for d in ["assets/shared/models", "assets/materials", "scenes"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    let shape = "(shape: Box(size: (2.0, 2.0, 2.0)), color: (200, 100, 50, 255))";
    let write = |file: &str, text: &str| std::fs::write(dir.join(file), text).unwrap();
    write(
        "trino.toml",
        "[project]\nname = \"views\"\ntitle = \"Views\"\n\n[n64]\npackage = \"v\"\n\n\
         [3ds]\npackage = \"v\"\nbin = \"v\"\n",
    );
    write(
        "assets/manifest.toml",
        "version = 1\n\n[models.near]\nfile = \"models/near.prim.ron\"\n\n\
         [models.far]\nfile = \"models/far.prim.ron\"\n",
    );
    write("assets/shared/models/near.prim.ron", shape);
    write("assets/shared/models/far.prim.ron", shape);
    write(
        "assets/materials/shiny.material.ron",
        "(version: 1, gloss: 51, metal: 102)",
    );
    write(
        "scenes/box.scene.ron",
        "(version: 7, name: \"box\", environment: (
            camera: (eye: (0.0, 0.0, -5.0), target: (0.0, 0.0, 0.0), fov: 60.0),
            light: (dir: (0.3, -0.7, 0.6), color: (255, 255, 255), ambient: 0.3,
                ambient_color: (255, 255, 255)),
         ), entities: [(name: \"box\", model: Some((
            path: \"models/near\", material: Some(\"materials/shiny\"),
            lod: [(distance: 3.0, path: Some(\"models/far\"))],
         )))])",
    );
    dir
}

fn numbers(v: &serde_json::Value) -> Vec<f64> {
    match v {
        serde_json::Value::Array(all) => all.iter().filter_map(|n| n.as_f64()).collect(),
        one => one.as_f64().into_iter().collect(),
    }
}

#[test]
fn every_view_answers_with_no_display() {
    let dir = project("view-cli");
    for view in DebugView::active() {
        let png = format!("target/{}.png", view.key());
        let args = [
            "scene",
            "shot",
            "scenes/box.scene.ron",
            "--view",
            view.key(),
            "--probe",
            "48,27",
            "--probe",
            "2,2",
            "--size",
            "96x54",
            "--out",
            &png,
            "--json",
        ];
        let o = xtask(&dir, &args);
        if gpu_missing(&o) {
            return;
        }
        assert!(o.status.success(), "{}: {}", view.key(), said(&o));
        // JSON and nothing else.
        let j: serde_json::Value = serde_json::from_slice(&o.stdout)
            .unwrap_or_else(|e| panic!("{}: {e}: {}", view.key(), said(&o)));
        assert_eq!(j["view"], view.key());
        assert_eq!((&j["width"], &j["height"]), (&96.into(), &54.into()));
        assert!(dir.join(&png).is_file(), "{}", view.key());
        let (hit, sky) = (&j["probes"][0], &j["probes"][1]);
        assert_eq!((&hit["x"], &hit["y"]), (&48.into(), &27.into()));
        assert_eq!(sky["value"], serde_json::Value::Null, "{}", view.key());
        assert_eq!(sky["text"], "nothing", "{}", view.key());
        let painted = [200.0 / 255.0, 100.0 / 255.0, 50.0 / 255.0];
        let want: &[f64] = match view {
            DebugView::Base | DebugView::Masks => &painted,
            DebugView::Normals => &[0.0, 0.0, -1.0],
            DebugView::Depth => &[4.0],
            DebugView::Gloss => &[0.2],
            DebugView::Metal => &[0.4],
            DebugView::Occlusion | DebugView::Overdraw => &[1.0],
            // (No parallax on the box.)
            DebugView::Steps => &[0.0],
            DebugView::Lod => {
                assert_eq!(hit["value"], "LOD 1");
                continue;
            }
            DebugView::Batches => {
                assert_eq!(numbers(&hit["value"]).len(), 1, "{hit}");
                continue;
            }
            // (The face's diagonal goes through its middle or not, by how
            // the box was cut: only that it reads.)
            DebugView::Wire => {
                assert!((0.0..=1.0).contains(&numbers(&hit["value"])[0]), "{hit}");
                continue;
            }
            // (The box reads no texture: `density_...` below is for one.)
            DebugView::Density => {
                assert_eq!(hit["value"], serde_json::Value::Null, "{hit}");
                assert_eq!(hit["text"], "no texture", "{hit}");
                continue;
            }
            DebugView::Off => unreachable!(),
        };
        let got = numbers(&hit["value"]);
        assert_eq!(got.len(), want.len(), "{}: {hit}", view.key());
        for (g, w) in got.iter().zip(want) {
            assert!((g - w).abs() < 0.006, "{}: {hit}, not {want:?}", view.key());
        }
    }
}

#[test]
fn a_view_is_asked_for_by_name_and_says_what_it_can_not_do() {
    let dir = project("view-cli-errors");
    let shot = |extra: &[&str]| {
        let mut args = vec!["scene", "shot", "scenes/box.scene.ron"];
        args.extend(extra);
        xtask(&dir, &args)
    };
    // Nothing here needs a GPU: it is refused before one is asked for.
    for (args, why) in [
        (&["--view", "bogus"][..], "overdraw"),
        (&["--probe", "4,4"], "--view"),
        (&["--view", "depth", "--probe", "4"], "--probe 4"),
        (&["--view", "depth", "--range", "9"], "--range 9"),
    ] {
        let o = shot(args);
        assert!(!o.status.success(), "{args:?}");
        assert!(said(&o).contains(why), "{args:?}: {}", said(&o));
    }
    let o = shot(&["--view", "depth", "--size", "96x54", "--probe", "96,0"]);
    if gpu_missing(&o) {
        return;
    }
    assert!(
        !o.status.success() && said(&o).contains("96x54"),
        "{}",
        said(&o)
    );
    // A console's look has four of them.
    let o = shot(&["--platform", "n64", "--view", "normals"]);
    assert!(!o.status.success(), "{}", said(&o));
    assert!(said(&o).contains("base, masks, lod, wire"), "{}", said(&o));
    // For a person: the legend's range and the value in words.
    let args = ["--view", "depth", "--range", "2,8", "--size", "96x54"];
    let o = shot(&[&args[..], &["--probe", "48,27"]].concat());
    assert!(o.status.success(), "{}", said(&o));
    assert!(said(&o).contains("48,27: 4.00 m"), "{}", said(&o));
    let o = shot(&[&args[..], &["--json"]].concat());
    let j: serde_json::Value = serde_json::from_slice(&o.stdout).expect("JSON");
    assert_eq!(j["legend"][0]["label"], "2 m", "{j}");
    assert_eq!(j["legend"][1]["label"], "8 m", "{j}");
}

/// A box of 1 m whose faces each hold one repeat of a 64x64 checker, and the
/// `[art]` that holds it to 64 px/m.
fn textured(name: &str, art: &str) -> PathBuf {
    let dir = project(name);
    let write = |file: &str, text: &str| std::fs::write(dir.join(file), text).unwrap();
    std::fs::create_dir_all(dir.join("assets/shared/textures")).unwrap();
    let file = std::fs::File::create(dir.join("assets/shared/textures/check.png")).unwrap();
    let mut enc = png::Encoder::new(file, 64, 64);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let rgba: Vec<u8> = (0..64 * 64)
        .flat_map(|i| {
            let v = if (i % 64 / 8 + i / 64 / 8) % 2 == 0 {
                230
            } else {
                40
            };
            [v, v, v, 255]
        })
        .collect();
    enc.write_header().unwrap().write_image_data(&rgba).unwrap();
    write(
        "assets/manifest.toml",
        &format!(
            "version = 1\n{art}\n[sprites.check]\nfile = \"textures/check.png\"\n\
             [models.cube]\nfile = \"models/cube.prim.ron\"\ntexture = \"sprites/check\"\n"
        ),
    );
    write(
        "assets/shared/models/cube.prim.ron",
        "(shape: Box(size: (1.0, 1.0, 1.0)))",
    );
    write(
        "scenes/cube.scene.ron",
        "(version: 7, name: \"cube\", environment: (
            camera: (eye: (0.0, 0.0, -3.0), target: (0.0, 0.0, 0.0), fov: 60.0),
         ), entities: [(name: \"cube\", model: Some((path: \"models/cube\")))])",
    );
    dir
}

/// The color of pixel (`x`, `y`) of the PNG at `path`.
fn pixel(path: &Path, x: u32, y: u32) -> [u8; 3] {
    let file = std::io::BufReader::new(std::fs::File::open(path).unwrap());
    let mut reader = png::Decoder::new(file).read_info().unwrap();
    let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut rgba).unwrap();
    let at = ((y * info.width + x) * 4) as usize;
    [rgba[at], rgba[at + 1], rgba[at + 2]]
}

/// `--view density --probe` says texels per meter, the number the reports
/// measure, and paints it by the project's `[art]` target (issue #363).
#[test]
fn density_probes_are_the_reports_texels_per_meter() {
    let art = "[art]\ntexel_density = { pc = 64, n64 = 16 }\ntolerance = 0.25\n";
    let dir = textured("view-cli-density", art);
    let shot = |extra: &[&str], png: &str| {
        let mut args = vec![
            "scene",
            "shot",
            "scenes/cube.scene.ron",
            "--view",
            "density",
        ];
        args.extend(["--size", "96x54", "--probe", "48,27", "--probe", "2,2"]);
        args.extend(["--out", png, "--json"]);
        args.extend(extra);
        xtask(&dir, &args)
    };
    let o = shot(&[], "target/density.png");
    if gpu_missing(&o) {
        return;
    }
    assert!(o.status.success(), "{}", said(&o));
    let j: serde_json::Value = serde_json::from_slice(&o.stdout).expect("JSON");
    // What `model inspect` measures of the same model.
    let manifest = trino_asset_pipeline::Manifest::load(&dir.join("assets/manifest.toml")).unwrap();
    let surfaces =
        trino_asset_pipeline::texel::model(&dir.join("assets"), &manifest, "cube").unwrap();
    let report = (surfaces.iter())
        .find(|s| s.platform == trino_asset_pipeline::Platform::Pc)
        .unwrap();
    assert!((report.spread.median - 64.0).abs() < 0.5, "{report:?}");
    let got = j["probes"][0]["value"].as_f64().expect("texels per meter") as f32;
    assert!((got - report.spread.median).abs() < 0.3, "{got} {report:?}");
    assert_eq!(j["probes"][0]["text"], "64 px/m", "{j}");
    assert_eq!(j["probes"][1]["text"], "nothing", "{j}");
    assert_eq!(j["target"].as_f64(), Some(64.0), "{j}");
    assert_eq!(j["tolerance"].as_f64(), Some(0.25), "{j}");
    let expect = |px: f32, target: f32| {
        let c = trino_core::texel_density::view_color(px, target, 0.25);
        [c.r, c.g, c.b]
    };
    let shown = pixel(&dir.join("target/density.png"), 48, 27);
    assert_eq!(shown, expect(got, 64.0), "on target: grey");
    // Held to another target it is over it, and says so in the legend.
    let o = shot(&["--density", "16"], "target/density-16.png");
    assert!(o.status.success(), "{}", said(&o));
    let j: serde_json::Value = serde_json::from_slice(&o.stdout).expect("JSON");
    assert_eq!(j["target"].as_f64(), Some(16.0), "{j}");
    assert_eq!(j["legend"][1]["label"], "16 px/m", "{j}");
    let over = pixel(&dir.join("target/density-16.png"), 48, 27);
    assert_eq!(over, expect(got, 16.0));
    assert_ne!(over, shown);
    // A wrong one is refused.
    let o = shot(&["--density", "0"], "target/none.png");
    assert!(
        !o.status.success() && said(&o).contains("--density 0"),
        "{}",
        said(&o)
    );
}

/// Two 1 m walls side by side facing the camera: the first names surface 0 of
/// a palette, on UVs of one repeat, the second surface 1, which reads the
/// world's plane and not its UVs of three repeats.
fn painted(name: &str, art: &str) -> PathBuf {
    let dir = textured(name, art);
    let assets = dir.join("assets");
    let mut bin = Vec::new();
    let mut floats = |values: &[f32]| {
        let from = bin.len();
        bin.extend(values.iter().flat_map(|v| v.to_le_bytes()));
        (from, bin.len() - from)
    };
    // Bottom left, bottom right, top left, top right of each wall.
    let corners: Vec<[f32; 2]> = [-1.1f32, 0.1]
        .iter()
        .flat_map(|&x| [[x, -0.5], [x + 1.0, -0.5], [x, 0.5], [x + 1.0, 0.5]])
        .collect();
    let positions: Vec<f32> = corners.iter().flat_map(|c| [c[0], c[1], 0.0]).collect();
    let uvs: Vec<f32> = (corners.iter().enumerate())
        .flat_map(|(i, c)| {
            let repeats = if i < 4 { 1.0 } else { 3.0 };
            let left = if i < 4 { -1.1 } else { 0.1 };
            [(c[0] - left) * repeats, (0.5 - c[1]) * repeats]
        })
        .collect();
    let entries: Vec<f32> = (0..8).map(|i| f32::from(i >= 4)).collect();
    let views = [
        floats(&positions),
        floats(&[0.0f32, 0.0, -1.0].repeat(8)),
        floats(&uvs),
        floats(&entries),
    ];
    let from = bin.len();
    let indices: Vec<u16> = [0u16, 4]
        .iter()
        .flat_map(|&q| [0u16, 2, 1, 1, 2, 3].map(|i| q + i))
        .collect();
    bin.extend(indices.iter().flat_map(|v| v.to_le_bytes()));
    let views: Vec<String> = (views.iter().copied())
        .chain([(from, bin.len() - from)])
        .map(|(o, n)| format!(r#"{{"buffer":0,"byteOffset":{o},"byteLength":{n}}}"#))
        .collect();
    let accessor = |view: usize, ty: &str, kind: u32, count: usize, more: &str| {
        format!(
            r#"{{"bufferView":{view},"componentType":{kind},"count":{count},"type":"{ty}"{more}}}"#
        )
    };
    let accessors = [
        accessor(
            0,
            "VEC3",
            5126,
            8,
            r#","min":[-1.1,-0.5,0],"max":[1.1,0.5,0]"#,
        ),
        accessor(1, "VEC3", 5126, 8, ""),
        accessor(2, "VEC2", 5126, 8, ""),
        accessor(3, "SCALAR", 5126, 8, ""),
        accessor(4, "SCALAR", 5123, 12, ""),
    ];
    std::fs::write(assets.join("shared/models/painted.bin"), &bin).unwrap();
    std::fs::write(
        assets.join("shared/models/painted.gltf"),
        format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],
"nodes":[{{"mesh":0}}],"meshes":[{{"primitives":[{{"attributes":
{{"POSITION":0,"NORMAL":1,"TEXCOORD_0":2,"_ENTRY":3}},"indices":4}}]}}],
"buffers":[{{"uri":"painted.bin","byteLength":{}}}],
"bufferViews":[{}],"accessors":[{}]}}"#,
            bin.len(),
            views.join(","),
            accessors.join(",")
        ),
    )
    .unwrap();
    std::fs::create_dir_all(assets.join("surfaces")).unwrap();
    std::fs::write(
        assets.join("surfaces/walls.palette.ron"),
        r#"(version: 1, span_m: 2.0, entries: [
            (index: 0, name: "plaster", color: "sprites/plaster"),
            (index: 1, name: "brick", color: "sprites/brick", uv_scale: 4.0, project: true),
        ])"#,
    )
    .unwrap();
    let mut manifest = std::fs::read_to_string(assets.join("manifest.toml")).unwrap();
    for sprite in ["plaster", "brick"] {
        std::fs::copy(
            assets.join("shared/textures/check.png"),
            assets.join(format!("shared/textures/{sprite}.png")),
        )
        .unwrap();
        manifest +=
            &format!("[sprites.{sprite}]\nfile = \"textures/{sprite}.png\"\npalette_only = true\n");
    }
    manifest += "[palettes.walls]\nfile = \"surfaces/walls.palette.ron\"\n\
                 [models.painted]\nfile = \"models/painted.gltf\"\npalette = \"surfaces/walls\"\n";
    std::fs::write(assets.join("manifest.toml"), manifest).unwrap();
    std::fs::write(
        dir.join("scenes/painted.scene.ron"),
        "(version: 7, name: \"painted\", environment: (
            camera: (eye: (0.0, 0.0, -3.0), target: (0.0, 0.0, 0.0), fov: 60.0),
         ), entities: [(name: \"walls\", model: Some((path: \"models/painted\")))])",
    )
    .unwrap();
    dir
}

/// A palette wall's probes are what `model inspect` measures of each surface
/// (issue #363): the renderer's density view reads the same texture at the
/// same tiling.
#[test]
fn a_palettes_probes_are_the_reports_texels_per_meter() {
    let art = "[art]\ntexel_density = { pc = 64 }\ntolerance = 0.25\n";
    let dir = painted("view-cli-palette-density", art);
    let args = [
        "scene",
        "shot",
        "scenes/painted.scene.ron",
        "--view",
        "density",
        "--size",
        "96x54",
        "--probe",
        "39,27",
        "--probe",
        "57,27",
        "--out",
        "target/density.png",
        "--json",
    ];
    let o = xtask(&dir, &args);
    if gpu_missing(&o) {
        return;
    }
    assert!(o.status.success(), "{}", said(&o));
    let j: serde_json::Value = serde_json::from_slice(&o.stdout).expect("JSON");
    let manifest = trino_asset_pipeline::Manifest::load(&dir.join("assets/manifest.toml")).unwrap();
    let surfaces =
        trino_asset_pipeline::texel::model(&dir.join("assets"), &manifest, "painted").unwrap();
    let mut report: Vec<f32> = (surfaces.iter())
        .filter(|s| s.platform == trino_asset_pipeline::Platform::Pc)
        .map(|s| s.spread.median)
        .collect();
    report.sort_by(f32::total_cmp);
    assert_eq!(report.len(), 2, "{surfaces:?}");
    assert!((report[0] - 64.0).abs() < 0.5, "{surfaces:?}");
    assert!((report[1] - 128.0).abs() < 1.0, "{surfaces:?}");
    let mut probes: Vec<(f32, [u8; 3])> = [(0, 39), (1, 57)]
        .map(|(i, x)| {
            let value = j["probes"][i]["value"].as_f64().expect("texels per meter");
            (value as f32, pixel(&dir.join("target/density.png"), x, 27))
        })
        .into();
    probes.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (&(got, shown), want) in probes.iter().zip(&report) {
        assert!((got - want).abs() < want * 0.01, "{got} {want} {j}");
        let c = trino_core::texel_density::view_color(got, 64.0, 0.25);
        assert_eq!(shown, [c.r, c.g, c.b], "{got}");
    }
    assert_ne!(probes[0].1, probes[1].1);
}
