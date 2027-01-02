//! `cargo xtask model inspect` — the art acceptance gate — through the
//! real binary: glTF and fake-object masters bake like the engine bakes
//! them, and the report (text and `--json`) carries the numbers an artist
//! or agent gates on: triangles, joints, clips, bounds and the N64 cost.

use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::Value;

#[path = "support/two_materials.rs"]
mod two_materials;
use two_materials::write_two_material_gltf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn inspect(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["model", "inspect"])
        .args(args)
        .current_dir(root())
        .env_remove("TRINO_PROJECT")
        .output()
        .expect("spawn xtask")
}

fn json(args: &[&str]) -> (bool, Value) {
    let mut all = args.to_vec();
    all.push("--json");
    let o = inspect(&all);
    let v: Value = serde_json::from_slice(&o.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&o.stdout)));
    (o.status.success(), v)
}

fn clip<'a>(v: &'a Value, name: &str) -> &'a Value {
    v["clips"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("no clip `{name}` in {v}"))
}

/// The engine's own bake of the same file, for cross-checking the report.
fn baked(path: &str, opts: &trino_asset_pipeline::ModelOptions) -> Vec<u8> {
    trino_asset_pipeline::bake_model(&root().join(path), opts).unwrap()
}

#[test]
fn static_glb_reports_its_mesh_and_n64_cost() {
    // A prop standing on y = 0 (the centered cube would warn about it).
    let file = "assets/shared/models/castle64/boar.glb";
    let (ok, v) = json(&[file]);
    assert!(ok, "{v}");
    assert_eq!(v["ok"], true);
    let blob = baked(file, &Default::default());
    let mesh = trino_core::Mesh::from_tmdl(&blob).unwrap();
    assert_eq!(v["bytes"], blob.len());
    assert_eq!(v["vertices"], mesh.vertex_count);
    assert_eq!(v["triangles"], mesh.index_count / 3);
    assert_eq!(v["joints"], 0);
    assert_eq!(v["clips"].as_array().unwrap().len(), 0);
    let expect_us = trino_core::perf::N64_COST
        .mesh_draw_us(mesh.vertex_count as u32, (mesh.index_count / 3) as u32);
    assert_eq!(v["n64_draw_us"], expect_us);
    let pct = v["n64_frame_percent"].as_f64().unwrap();
    let want = expect_us as f64 / trino_core::perf::FRAME_30FPS_US as f64 * 100.0;
    assert!((pct - want).abs() < 0.06, "{pct} vs {want}");
    let size: Vec<f64> = v["size"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect();
    let (_, radius) = mesh.bounds().unwrap();
    assert!((v["radius"].as_f64().unwrap() - radius as f64).abs() < 1e-4);
    assert!(size.iter().all(|&s| s > 0.0), "{size:?}");
    assert!(
        radius as f64 >= size.iter().cloned().fold(0.0, f64::max) / 2.0 - 1e-4,
        "the bounding sphere holds the box"
    );
    assert_eq!(v["warnings"].as_array().unwrap().len(), 0);
    assert_eq!(v["errors"].as_array().unwrap().len(), 0);

    let o = inspect(&[file]);
    assert!(o.status.success());
    let t = String::from_utf8_lossy(&o.stdout);
    assert!(
        t.contains(&format!(
            "{} triangles, {} vertices",
            mesh.index_count / 3,
            mesh.vertex_count
        )),
        "{t}"
    );
    assert!(t.contains("N64 cost estimate"), "{t}");
    assert!(t.contains("OK — bakes for PC, N64 and 3DS"), "{t}");
    assert!(
        !t.contains("skeleton"),
        "a static mesh has no skeleton line"
    );
}

#[test]
fn animated_glb_reports_its_skeleton_and_clips() {
    let file = "assets/shared/models/showcase/robot.glb";
    let (ok, v) = json(&[file]);
    assert!(ok, "{v}");
    let joints = v["joints"].as_u64().unwrap();
    assert!(joints >= 2, "{v}");
    assert_eq!(v["blended_vertices"], 0, "rigid by default");
    let names: Vec<&str> = v["clips"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    let mut want = trino_asset_pipeline::clip_names(&root().join(file));
    want.sort();
    let mut got: Vec<String> = names.iter().map(|s| s.to_string()).collect();
    got.sort();
    assert_eq!(got, want, "every clip is named");
    // Default 15 fps sampling: frames = seconds * fps + 1.
    for c in v["clips"].as_array().unwrap() {
        let (s, f) = (
            c["seconds"].as_f64().unwrap(),
            c["frames"].as_u64().unwrap(),
        );
        assert_eq!(f, (s * 15.0).round() as u64 + 1, "{c}");
        assert_eq!(c["loop"], true, "clips loop by default");
    }

    // --fps resamples; --once makes a clip hold its last frame.
    let first = names[0];
    let (_, v30) = json(&[file, "--fps", "30", "--once", first]);
    let c15 = clip(&v, first);
    let c30 = clip(&v30, first);
    assert_eq!(c30["seconds"], c15["seconds"]);
    assert_eq!(
        c30["frames"].as_u64().unwrap(),
        (c30["seconds"].as_f64().unwrap() * 30.0).round() as u64 + 1
    );
    assert_eq!(c30["loop"], false, "--once {first}");
    let other = names.iter().find(|n| **n != first).unwrap();
    assert_eq!(clip(&v30, other)["loop"], true);

    let o = inspect(&[file, "--once", first]);
    let t = String::from_utf8_lossy(&o.stdout);
    assert!(
        t.contains(&format!("rigid skeleton: {joints} joint(s)")),
        "{t}"
    );
    assert!(t.contains(&format!("clip `{first}`:")), "{t}");
    assert!(t.contains("plays once") && t.contains("loops"), "{t}");
}

#[test]
fn smooth_flag_keeps_two_joint_weights() {
    let file = "assets/shared/models/proxies/selftest-strip.gltf";
    let (_, rigid) = json(&[file]);
    let (ok, smooth) = json(&[file, "--smooth"]);
    assert!(ok, "{smooth}");
    assert_eq!(rigid["blended_vertices"], 0);
    let blended = smooth["blended_vertices"].as_u64().unwrap();
    assert!(blended >= 1, "{smooth}");
    assert!(
        smooth["bytes"].as_u64().unwrap() > rigid["bytes"].as_u64().unwrap(),
        "SKW2 adds a section"
    );
    // A skeleton with no clips is flagged, not rejected.
    assert!(
        smooth["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("skeleton without clips")),
        "{smooth}"
    );
    let o = inspect(&[file, "--smooth"]);
    let t = String::from_utf8_lossy(&o.stdout);
    assert!(
        t.contains(&format!(
            "smooth skeleton: {} joint(s), {blended} vertices blend two joints",
            smooth["joints"]
        )),
        "{t}"
    );
}

#[test]
fn fake_objects_bake_and_heavy_or_centered_ones_warn() {
    let (ok, v) = json(&["assets/shared/models/proxies/crate.prim.ron"]);
    assert!(ok, "{v}");
    assert!(v["triangles"].as_u64().unwrap() >= 12, "{v}");

    // A dense sphere around its center: over a quarter of the N64 frame,
    // and its origin is not at its base.
    let tmp = tempfile::tempdir().unwrap();
    let ball = tmp.path().join("ball.prim.ron");
    std::fs::write(
        &ball,
        "(shape: Sphere(radius: 1.0), segments: 48, pivot: Center)",
    )
    .unwrap();
    let (ok, v) = json(&[ball.to_str().unwrap()]);
    assert!(ok, "warnings do not fail the gate: {v}");
    let warnings: Vec<&str> = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w.as_str().unwrap())
        .collect();
    assert!(
        warnings.iter().any(|w| w.contains("of a 30 fps frame")),
        "{warnings:?}"
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("origin is not at the base")),
        "{warnings:?}"
    );
    let min_y = v["min"][1].as_f64().unwrap();
    assert!((min_y + 1.0).abs() < 0.01, "{min_y}");
    let o = inspect(&[ball.to_str().unwrap()]);
    assert!(String::from_utf8_lossy(&o.stdout).contains("  warning: "));

    // A relative path resolves against the working directory.
    let rel = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["model", "inspect", "ball.prim.ron", "--json"])
        .current_dir(tmp.path())
        .env_remove("TRINO_PROJECT")
        .output()
        .unwrap();
    assert!(
        rel.status.success(),
        "{}",
        String::from_utf8_lossy(&rel.stderr)
    );
}

#[test]
fn bad_invocations_and_files_fail() {
    let usage = inspect(&[]);
    assert!(!usage.status.success());
    assert!(String::from_utf8_lossy(&usage.stderr).contains("cargo xtask model inspect <file"));

    let cube = "assets/shared/models/cube.glb";
    for (args, msg) in [
        (&[cube, "--wat"][..], "unknown flag `--wat`"),
        (&[cube, "--fps"], "--fps needs a number"),
        (&[cube, "--fps", "fast"], "--fps needs a number"),
    ] {
        let o = inspect(args);
        assert!(!o.status.success(), "{args:?}");
        assert!(
            String::from_utf8_lossy(&o.stderr).contains(msg),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    }

    let (ok, v) = json(&["/no/such/model.glb"]);
    assert!(!ok);
    assert_eq!(v["ok"], false);
    assert!(v["error"].as_str().unwrap().contains("model.glb"), "{v}");
    let o = inspect(&["/no/such/model.glb"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).starts_with("error: "));

    // Not a model at all.
    let tmp = tempfile::tempdir().unwrap();
    let junk = tmp.path().join("junk.glb");
    std::fs::write(&junk, b"not a gltf").unwrap();
    let (ok, v) = json(&[junk.to_str().unwrap()]);
    assert!(!ok && v["ok"] == false, "{v}");
}

#[test]
fn color_slots_are_counted_per_slot() {
    let file = "assets/shared/models/proxies/selftest-slots.gltf";
    let (ok, v) = json(&[file]);
    assert!(ok, "{v}");
    // Three quads in slots 0, 1 and 4.
    assert_eq!(
        v["slot_vertices"],
        serde_json::json!([4, 4, 0, 0, 4]),
        "{v}"
    );
    let t = String::from_utf8_lossy(&inspect(&[file]).stdout).to_string();
    assert!(
        t.contains("color slots: 4 vertices keep their color; slots 1-4 have 4 / 0 / 0 / 4"),
        "{t}"
    );
    // No `_SLOT`: no slot report.
    let (_, cube) = json(&["assets/shared/models/cube.glb"]);
    assert_eq!(cube["slot_vertices"], serde_json::Value::Null);
}

/// `--anim`: every clip's measurements, in text and JSON — the showcase
/// robot's walk skates and dips under the floor, and the report says so.
#[test]
fn anim_flag_measures_every_clip() {
    let (ok, v) = json(&["assets/shared/models/showcase/robot.glb", "--anim"]);
    assert!(ok, "warnings don't fail the gate: {v}");
    let anim = v["anim"].as_array().expect("anim measurements");
    let walk = anim.iter().find(|c| c["name"] == "walk").unwrap();
    assert!(walk["foot_slide"].as_f64().unwrap() > 0.05, "{walk}");
    assert!(walk["lowest"].as_f64().unwrap() < -0.02, "{walk}");
    assert_eq!(walk["feet"].as_array().unwrap().len(), 2);
    let idle = anim.iter().find(|c| c["name"] == "idle").unwrap();
    assert_eq!(idle["warnings"].as_array().unwrap().len(), 0, "{idle}");
    let warnings = v["warnings"].to_string();
    assert!(
        warnings.contains("clip `walk`: a planted foot slides"),
        "{warnings}"
    );
    // Without the flag nothing is measured.
    let (_, plain) = json(&["assets/shared/models/showcase/robot.glb"]);
    assert!(plain["anim"].is_null());
    let o = inspect(&["assets/shared/models/showcase/robot.glb", "--anim"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("clip `walk`: stride"), "{text}");
}

/// `model pose` writes a static model of a clip's pose into the project
/// and declares it; bad invocations say why.
#[test]
fn model_pose_exports_a_static_model() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("assets/shared/models/showcase")).unwrap();
    std::fs::copy(
        root().join("assets/shared/models/showcase/robot.glb"),
        dir.join("assets/shared/models/showcase/robot.glb"),
    )
    .unwrap();
    std::fs::write(
        dir.join("assets/manifest.toml"),
        "version = 1\n\n[models.robot]\nfile = \"models/showcase/robot.glb\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("trino.toml"),
        "[project]\nname = \"r\"\ntitle = \"R\"\n\n[n64]\npackage = \"r\"\n\n[3ds]\npackage = \"r\"\nbin = \"r\"\n",
    )
    .unwrap();
    let p = dir.to_str().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(args)
            .current_dir(root())
            .env_remove("TRINO_PROJECT")
            .output()
            .unwrap()
    };
    let o = run(&[
        "model",
        "pose",
        "models/robot",
        "--clip",
        "wave",
        "--time",
        "0.6",
        "--name",
        "robot-wave",
        "--project",
        p,
    ]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        out.contains("wrote assets/shared/models/poses/robot-wave.gltf"),
        "{out}"
    );
    assert!(out.contains("declared [models.robot-wave]"), "{out}");
    let file = dir.join("assets/shared/models/poses/robot-wave.gltf");
    let (ok, v) = json(&[file.to_str().unwrap()]);
    assert!(ok);
    assert_eq!(v["joints"], 0, "static: no skeleton");
    let robot = json(&["assets/shared/models/showcase/robot.glb"]).1;
    assert_eq!(v["triangles"], robot["triangles"]);
    for (args, needle) in [
        (
            &["model", "pose", "models/robot", "--project", p][..],
            "needs --name",
        ),
        (
            &[
                "model",
                "pose",
                "models/robot",
                "--clip",
                "fly",
                "--name",
                "x",
                "--project",
                p,
            ],
            "clip `fly`",
        ),
        (
            &[
                "model",
                "pose",
                "models/robot",
                "--time",
                "soon",
                "--name",
                "x",
                "--project",
                p,
            ],
            "--time",
        ),
        (
            &[
                "model",
                "pose",
                "models/ghost",
                "--name",
                "x",
                "--project",
                p,
            ],
            "not in the manifest",
        ),
        (&["model"], "cargo xtask model pose"),
    ] {
        let o = run(args);
        assert!(!o.status.success(), "{args:?}");
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(err.contains(needle), "{args:?}: {err}");
    }
}

#[test]
fn submeshes_are_listed_in_material_order_with_their_names() {
    let dir = tempfile::tempdir().unwrap();
    let file = write_two_material_gltf(dir.path());
    let file = file.to_str().unwrap();
    // Without the flag the model is one batch, as it always was.
    let (ok, v) = json(&[file]);
    assert!(ok, "{v}");
    assert!(v["submeshes"].as_array().unwrap().is_empty(), "{v}");
    // With it: one range per material, the wall (material 0) first.
    let (ok, v) = json(&[file, "--submeshes"]);
    assert!(ok, "{v}");
    let ranges = v["submeshes"].as_array().unwrap();
    assert_eq!(ranges.len(), 2, "{v}");
    assert_eq!(v["triangles"], 2);
    assert_eq!(ranges[0]["material_name"], "wall", "{v}");
    assert_eq!(ranges[1]["material_name"], "roof", "{v}");
    for r in ranges {
        assert_eq!(r["triangles"], 1, "{v}");
    }
    let o = inspect(&[file, "--submeshes"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("2 submeshes"), "{text}");
    assert!(text.contains("submesh 0"), "{text}");
    assert!(text.contains("wall") && text.contains("roof"), "{text}");
}

fn b64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.len();
        let v = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= n {
                T[(v >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

/// Two mesh nodes (`body`, and `arm` turning over a clip) and an empty,
/// `hand_socket`, under the arm: a hand socket in a node-animated file.
fn write_socket_gltf(path: &std::path::Path) {
    let mut buf: Vec<u8> = Vec::new();
    let mut f = |vals: &[f32]| {
        for v in vals {
            buf.extend_from_slice(&v.to_le_bytes());
        }
    };
    f(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    f(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
    for i in [0u16, 1, 2, 0] {
        buf.extend_from_slice(&i.to_le_bytes());
    }
    let h = std::f32::consts::FRAC_PI_4;
    let mut f = |vals: &[f32]| {
        for v in vals {
            buf.extend_from_slice(&v.to_le_bytes());
        }
    };
    f(&[0.0, 1.0]);
    f(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, h.sin(), h.cos()]);
    let json = format!(
        r#"{{
  "asset": {{"version": "2.0"}}, "scene": 0, "scenes": [{{"nodes": [0]}}],
  "nodes": [
    {{"name": "body", "mesh": 0, "children": [1]}},
    {{"name": "arm", "mesh": 0, "translation": [2.0, 0.0, 0.0], "children": [2]}},
    {{"name": "hand_socket", "translation": [1.0, 0.5, 0.0]}}
  ],
  "meshes": [{{"primitives": [{{"attributes": {{"POSITION": 0, "NORMAL": 1}}, "indices": 2}}]}}],
  "animations": [{{"name": "wave",
    "samplers": [{{"input": 3, "output": 4, "interpolation": "LINEAR"}}],
    "channels": [{{"sampler": 0, "target": {{"node": 1, "path": "rotation"}}}}]}}],
  "buffers": [{{"byteLength": {len}, "uri": "data:application/octet-stream;base64,{data}"}}],
  "bufferViews": [
    {{"buffer": 0, "byteOffset": 0, "byteLength": 36}},
    {{"buffer": 0, "byteOffset": 36, "byteLength": 36}},
    {{"buffer": 0, "byteOffset": 72, "byteLength": 6}},
    {{"buffer": 0, "byteOffset": 80, "byteLength": 8}},
    {{"buffer": 0, "byteOffset": 88, "byteLength": 32}}
  ],
  "accessors": [
    {{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [1,1,0]}},
    {{"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3"}},
    {{"bufferView": 2, "componentType": 5123, "count": 3, "type": "SCALAR"}},
    {{"bufferView": 3, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [1]}},
    {{"bufferView": 4, "componentType": 5126, "count": 2, "type": "VEC4"}}
  ]
}}"#,
        len = buf.len(),
        data = b64(&buf),
    );
    std::fs::write(path, json).unwrap();
}

#[test]
fn markers_and_joint_boxes_are_listed() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("socket.gltf");
    write_socket_gltf(&file);
    let file = file.to_str().unwrap();

    // Markers always; joint boxes only when asked for.
    let (ok, v) = json(&[file]);
    assert!(ok, "{v}");
    let markers = v["markers"].as_array().unwrap();
    assert_eq!(markers.len(), 1, "{v}");
    assert_eq!(markers[0]["name"], "hand_socket");
    assert_eq!(
        markers[0]["joint"], 2,
        "an animated file's empty is a joint"
    );
    assert_eq!(v["joint_bounds"].as_array().unwrap().len(), 0);

    let (ok, v) = json(&[file, "--joint-bounds"]);
    assert!(ok, "{v}");
    let boxes = v["joint_bounds"].as_array().unwrap();
    // The body and the arm own a triangle each; the empty owns nothing.
    assert_eq!(boxes.len(), 2, "{v}");
    assert_eq!(boxes[0]["joint"], 0);
    assert_eq!(boxes[1]["joint"], 1);
    assert_eq!(boxes[1]["min"], serde_json::json!([0.0, 0.0, 0.0]));
    assert_eq!(boxes[1]["max"], serde_json::json!([1.0, 1.0, 0.0]));

    // The baked blob agrees with the report.
    let opts = trino_asset_pipeline::ModelOptions {
        joint_bounds: true,
        ..Default::default()
    };
    let blob = trino_asset_pipeline::bake_model(std::path::Path::new(file), &opts).unwrap();
    let mesh = trino_core::Mesh::from_tmdl(&blob).unwrap();
    assert_eq!(mesh.marker("hand_socket").unwrap().joint, Some(2));
    assert!(mesh.joint_bounds(2).is_none());

    let o = inspect(&[file, "--joint-bounds"]);
    let t = String::from_utf8_lossy(&o.stdout);
    assert!(
        t.contains("marker `hand_socket`: joint 2 hand_socket"),
        "{t}"
    );
    assert!(t.contains("joint 1 arm box:"), "{t}");
}

#[test]
fn topology_summary_flags_and_profiles_work_in_text_and_json() {
    // Clean closed cube: summary line says closed, 1 island; --strict passes.
    let cube = "assets/shared/models/cube.glb";
    let (ok, v) = json(&[cube]);
    assert!(ok, "{v}");
    assert_eq!(v["topology"]["ok"], true, "{v}");
    assert_eq!(v["topology"]["islands"], 1);
    assert_eq!(v["topology"]["open_borders"], 0);
    assert!(v["topology"]["findings"].as_array().unwrap().is_empty());
    let t = String::from_utf8_lossy(&inspect(&[cube]).stdout).to_string();
    assert!(t.contains("  topology: closed, 1 island\n"), "{t}");
    assert!(inspect(&[cube, "--strict"]).status.success());

    // Open single-sided plane: default inspect keeps `warnings` empty and hints
    // `--topology`; `--topology` lists it and warns (exit 0); `--strict` fails (exit 1).
    let plane = "assets/shared/models/proxies/ground.prim.ron";
    let (ok, plain) = json(&[plane]);
    assert!(ok, "{plain}");
    assert_eq!(plain["topology"]["open_borders"], 1);
    assert_eq!(plain["topology"]["ok"], false);
    assert!(
        plain["warnings"].as_array().unwrap().is_empty(),
        "default inspect must not pollute warnings: {plain}"
    );
    let plain_text = String::from_utf8_lossy(&inspect(&[plane]).stdout).to_string();
    assert!(
        plain_text.contains("topology: 1 open border, 1 island (--topology lists them)"),
        "{plain_text}"
    );

    let (ok, with_topo) = json(&[plane, "--topology"]);
    assert!(ok, "--topology alone is warnings only: {with_topo}");
    assert!(
        with_topo["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("open-borders")),
        "{with_topo}"
    );
    let topo_text = String::from_utf8_lossy(&inspect(&[plane, "--topology"]).stdout).to_string();
    assert!(topo_text.contains("[warning] open-borders:"), "{topo_text}");
    assert!(!topo_text.contains("--topology lists them"), "{topo_text}");

    let (ok, strict) = json(&[plane, "--strict"]);
    assert!(!ok, "--strict fails on open border: {strict}");
    assert_eq!(strict["ok"], false);
    assert!(
        strict["errors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e.as_str().unwrap().contains("open-borders")),
        "{strict}"
    );

    // Unknown --profile names valid profiles.
    let bad = inspect(&[cube, "--profile", "bendy"]);
    assert!(!bad.status.success());
    let err = String::from_utf8_lossy(&bad.stderr);
    assert!(err.contains("bends, rigid, prop"), "{err}");
}

/// The levels the manifest asks for, as they came out: in the text, in the
/// JSON, and in the RAM `assets report` counts (issue #376).
#[test]
fn the_levels_of_detail_are_listed_and_counted() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    std::fs::create_dir_all(p.join("assets/shared/models")).unwrap();
    std::fs::write(
        p.join("assets/shared/models/ball.prim.ron"),
        "(shape: Sphere(radius: 1.0), segments: 32, pivot: Bottom)",
    )
    .unwrap();
    std::fs::write(
        p.join("trino.toml"),
        "[project]\nname = \"t\"\ntitle = \"T\"\n\n[n64]\npackage = \"t\"\n\n[3ds]\npackage = \"t\"\nbin = \"t\"\n",
    )
    .unwrap();
    let manifest = |more: &str| {
        let text = format!("version = 1\n\n[models.ball]\nfile = \"models/ball.prim.ron\"\n{more}");
        std::fs::write(p.join("assets/manifest.toml"), text).unwrap();
    };
    let run = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["--project", p.to_str().unwrap()])
            .args(args)
            .current_dir(root())
            .env_remove("TRINO_PROJECT")
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8(o.stdout).unwrap()
    };
    let used = || {
        let v: Value =
            serde_json::from_str(&run(&["assets", "report", "--platform", "n64", "--json"]))
                .unwrap();
        let boot = &v["platforms"][0]["scenarios"][0];
        assert_eq!(boot["name"], "boot");
        boot["bytes"].as_u64().unwrap_or_else(|| panic!("{boot}"))
    };
    manifest("");
    let (alone, text) = (used(), run(&["model", "inspect", "models/ball"]));
    assert!(!text.contains("levels of detail"), "{text}");
    manifest("lods = { error = [0.01, 0.05, 0.051] }\n");
    let text = run(&["model", "inspect", "models/ball"]);
    assert!(text.contains("levels of detail"), "{text}");
    assert!(text.contains("models/ball.lod1: "), "{text}");
    let v: Value =
        serde_json::from_str(&run(&["model", "inspect", "models/ball", "--json"])).unwrap();
    let levels = v["levels"].as_array().unwrap();
    assert_eq!(levels.len(), 3);
    let num = |i: usize, key: &str| levels[i][key].as_f64().unwrap();
    for (i, allowed) in [0.01, 0.05].into_iter().enumerate() {
        assert_eq!(levels[i]["path"], format!("models/ball.lod{}", i + 1));
        assert_eq!(levels[i]["drawn"], true);
        assert!(num(i, "error_m") > 0.0 && num(i, "error_m") <= allowed * 1.0001);
        // 935.3 pixels a metre at a metre, past the far corner of its box; the
        // N64's 240 lines show it from nearer.
        let reach = 6.0f64.sqrt();
        let pc = levels[i]["starts_m"]["pc"].as_f64().unwrap();
        let n64 = levels[i]["starts_m"]["n64"].as_f64().unwrap();
        assert!(
            (pc - (num(i, "error_m") * 935.3 + reach)).abs() < 0.1,
            "{}",
            levels[i]
        );
        assert!(n64 < pc && n64 > reach, "{}", levels[i]);
    }
    let full = v["triangles"].as_f64().unwrap();
    assert!(num(0, "triangles") < full && num(1, "triangles") < num(0, "triangles"));
    let bytes: f64 = (0..3).map(|i| num(i, "bytes")).sum();
    let more = (used() - alone) as f64;
    assert!(
        more > bytes * 0.5,
        "{more} more bytes of RAM for {bytes} of levels"
    );
}

#[test]
fn manifest_topology_allow_and_validation_errors_name_the_model() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    std::fs::create_dir_all(p.join("assets/shared/models")).unwrap();
    std::fs::write(
        p.join("assets/shared/models/sheet.prim.ron"),
        "(shape: Plane(size: (2.0, 2.0)))",
    )
    .unwrap();
    std::fs::write(
        p.join("trino.toml"),
        "[project]\nname = \"t\"\ntitle = \"T\"\n\n[n64]\npackage = \"t\"\n\n[3ds]\npackage = \"t\"\nbin = \"t\"\n",
    )
    .unwrap();
    let run_proj = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["--project", p.to_str().unwrap(), "model", "inspect"])
            .args(args)
            .current_dir(root())
            .env_remove("TRINO_PROJECT")
            .output()
            .unwrap()
    };

    // Valid allow + reason -> --strict passes!
    std::fs::write(
        p.join("assets/manifest.toml"),
        "version = 1\n\n[models.sheet]\nfile = \"models/sheet.prim.ron\"\n\
         topology = { profile = \"prop\", allow = [\"open-borders\"], reason = \"flat card\" }\n",
    )
    .unwrap();
    let o = run_proj(&["models/sheet", "--strict", "--json"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["topology"]["ok"], true);
    assert_eq!(v["topology"]["findings"][0]["allowed"], true);

    // Missing reason when allow is non-empty -> error naming the model.
    std::fs::write(
        p.join("assets/manifest.toml"),
        "version = 1\n\n[models.sheet]\nfile = \"models/sheet.prim.ron\"\n\
         topology = { allow = [\"open-borders\"] }\n",
    )
    .unwrap();
    let o = run_proj(&["models/sheet", "--strict"]);
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("sheet") && err.contains("reason"), "{err}");

    // Unknown check name -> error naming the model and listing valid checks.
    std::fs::write(
        p.join("assets/manifest.toml"),
        "version = 1\n\n[models.sheet]\nfile = \"models/sheet.prim.ron\"\n\
         topology = { allow = [\"not-a-check\"], reason = \"x\" }\n",
    )
    .unwrap();
    let o = run_proj(&["models/sheet"]);
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("sheet") && err.contains("not-a-check") && err.contains("open-borders"),
        "{err}"
    );

    // A wrong key and a wrong type name the model too.
    for (table, needle) in [
        ("{ profil = \"prop\" }", "profil"),
        ("{ allow = \"open-borders\", reason = \"x\" }", "sequence"),
    ] {
        std::fs::write(
            p.join("assets/manifest.toml"),
            format!(
                "version = 1\n\n[models.sheet]\nfile = \"models/sheet.prim.ron\"\n\
                 topology = {table}\n"
            ),
        )
        .unwrap();
        let o = run_proj(&["models/sheet"]);
        assert!(!o.status.success(), "{table}");
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(
            err.contains("model `sheet`") && err.contains(needle),
            "{table}: {err}"
        );
    }
}

#[test]
fn a_palette_model_lists_its_surfaces() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let write = |name: &str, bytes: &[u8]| {
        let path = p.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    };
    write(
        "trino.toml",
        b"[project]\nname = \"t\"\ntitle = \"T\"\n\n[n64]\npackage = \"t\"\n\n[3ds]\npackage = \"t\"\nbin = \"t\"\n",
    );
    // A 4x4 gray PNG, the one texture of every surface.
    let mut png_bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut png_bytes, 4, 4);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&[128; 64]).unwrap();
    writer.finish().unwrap();
    write("assets/shared/sprites/stone.png", &png_bytes);
    write(
        "assets/surfaces/town.palette.ron",
        b"(version: 1, entries: [(index: 0, name: \"plaster\", color: \"sprites/stone\"),\
          (index: 2, name: \"brick\", color: \"sprites/stone\")])",
    );
    write(
        "assets/shared/models/sheet.prim.ron",
        b"(shape: Plane(size: (2.0, 2.0)))",
    );
    write(
        "assets/manifest.toml",
        b"version = 1\n[sprites.stone]\nfile = \"sprites/stone.png\"\npalette_only = true\n\
          [palettes.town]\nfile = \"surfaces/town.palette.ron\"\n\
          [models.sheet]\nfile = \"models/sheet.prim.ron\"\npalette = \"surfaces/town\"\n",
    );
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["--project", p.to_str().unwrap(), "model", "inspect"])
            .args(args)
            .current_dir(root())
            .env_remove("TRINO_PROJECT")
            .output()
            .unwrap()
    };
    let o = run(&["models/sheet", "--json"]);
    let v: Value = serde_json::from_slice(&o.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&o.stdout)));
    assert_eq!(v["ok"], true, "{v}");
    let surf = &v["surf"];
    assert_eq!(surf["palette"], "surfaces/town", "{v}");
    let vertices = &v["vertices"];
    assert_eq!(surf["entries"][0]["name"], "plaster", "{v}");
    assert_eq!(surf["entries"][1]["entry"], 2, "{v}");
    assert_eq!(surf["entries"][1]["vertices"], 0, "{v}");
    // A fake object has no surface values: all of it is entry 0.
    assert_eq!(&surf["entries"][0]["vertices"], vertices, "{v}");
    assert_eq!(&surf["from"]["none"], vertices, "{v}");
    assert_eq!(surf["occlusion"]["min"], 255, "{v}");
    let text = String::from_utf8_lossy(&run(&["models/sheet"]).stdout).to_string();
    assert!(text.contains("surfaces of `surfaces/town`:"), "{text}");
    assert!(text.contains("0 `plaster`:"), "{text}");
}
