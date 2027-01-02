//! Relief edges seen (issue #368, ADR 0124): a temp project with a
//! procedural stone (its textures made here, CC0), shot by `scene shot` with
//! and without `relief_edges`: a corner, a wall top against the sky, an
//! eight-sided column, a shadow on the ground, and the three goldens, a wall
//! at a grazing angle (the flat middle meets the strip), the same wall with
//! a parallax (the march draws the middle and leaves the strip its
//! triangles) and a shelf pushed into the wall (the stones cut it). Every
//! picture is left in `target/evidence/relief`.
//!
//! GPU-gated like `post_cli.rs` (`TRINO_REQUIRE_GPU=1` fails instead of
//! skipping without an adapter). Bless with `TRINO_BLESS=1`.

use std::path::{Path, PathBuf};
use std::process::Command;

use trino_runner_pc::golden::{Goldens, read_png, write_png};

const W: u32 = 640;
const H: u32 = 360;
const CLEAR: [u8; 3] = [140, 180, 230];
const TOML: &str = "[project]\nname = \"relief\"\ntitle = \"Relief\"\nplatforms = [\"pc\"]\n";
const RELIEF: &str =
    "relief_edges = { material = \"materials/stone\", width = 0.2, divisions = 6 }\n";

/// The rest of a transform.
const STILL: &str = "rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn write(project: &Path, file: &str, text: &str) {
    let path = project.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A 128x128 running bond that tiles: four courses of two blocks. How far
/// into its mortar joint a texel is: 0 in the joint, 1 on a block's face.
fn bond(x: u32, y: u32) -> (f32, u32) {
    let course = y / 32;
    let x = (x + (course % 2) * 32) % 128;
    let (bx, by) = (x % 64, y % 32);
    let edge = bx.min(63 - bx).min(by).min(31 - by);
    (
        ((edge as f32 - 1.0) / 4.0).clamp(0.0, 1.0),
        course * 2 + x / 64,
    )
}

/// The stone's color and height, made from [`bond`].
fn textures(project: &Path) {
    let (mut color, mut height) = (Vec::new(), Vec::new());
    for y in 0..128u32 {
        for x in 0..128u32 {
            let (face, block) = bond(x, y);
            // A small deterministic grain, and a shade per block. The height has
            // none: noise there makes the slopes, and so the light, differ
            // between GPUs by more than the goldens allow.
            let grain = (x.wrapping_mul(73) ^ y.wrapping_mul(151)) % 13;
            let shade = 118 + (block * 37 % 40) + grain;
            let stone = (shade as f32 * face + 86.0 * (1.0 - face)) as u8;
            color.extend([stone, stone, stone.saturating_add(6), 255]);
            let h = (40.0 + face * (205.0 - 12.0 * (block % 3) as f32)) as u8;
            height.extend([h, h, h, 255]);
        }
    }
    let dir = project.join("assets/shared/sprites");
    std::fs::create_dir_all(&dir).unwrap();
    write_png(&dir.join("stone_c.png"), 128, 128, &color).unwrap();
    write_png(&dir.join("stone_h.png"), 128, 128, &height).unwrap();
}

fn prim(shape: &str, color: &str, extra: &str) -> String {
    format!("(shape: {shape}, color: {color}, pivot: Bottom{extra})")
}

struct Model {
    name: &'static str,
    prim: String,
}

fn project(name: &str) -> PathBuf {
    let dir = root().join("target/test-projects").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "trino.toml", TOML);
    textures(&dir);
    write(
        &dir,
        "assets/materials/stone.material.ron",
        "(version: 1, texture: Some(\"sprites/stone_c\"), \
         maps: (height: \"sprites/stone_h\", relief_mm: 60))",
    );
    write(
        &dir,
        "assets/materials/deep.material.ron",
        "(version: 1, texture: Some(\"sprites/stone_c\"), \
         maps: (height: \"sprites/stone_h\", relief_mm: 60), parallax: (depth_mm: 60))",
    );
    let white = "(255, 255, 255, 255)";
    let models = [
        Model {
            name: "block",
            prim: prim("Box(size: (1.4, 1.4, 1.4))", white, ""),
        },
        Model {
            name: "wall",
            prim: prim("Box(size: (3.0, 1.2, 0.4))", white, ""),
        },
        Model {
            name: "column",
            prim: prim(
                "Cylinder(radius: 0.4, height: 2.0)",
                white,
                ", segments: 8, smooth: false",
            ),
        },
    ];
    let mut manifest = String::from(
        "version = 1\n\n[sprites.stone_c]\nfile = \"sprites/stone_c.png\"\n\n\
         [sprites.stone_h]\nfile = \"sprites/stone_h.png\"\nkind = \"height\"\n\n\
         [models.shelf]\nfile = \"models/shelf.prim.ron\"\n\n\
         [models.ground]\nfile = \"models/ground.prim.ron\"\n",
    );
    for m in &models {
        write(
            &dir,
            &format!("assets/shared/models/{}.prim.ron", m.name),
            &m.prim,
        );
        for (name, relief) in [
            (m.name.to_string(), RELIEF),
            (format!("{}_flat", m.name), ""),
        ] {
            manifest.push_str(&format!(
                "\n[models.{name}]\nfile = \"models/{}.prim.ron\"\ntexture = \"sprites/stone_c\"\n\
                 {relief}",
                m.name
            ));
        }
    }
    write(
        &dir,
        "assets/shared/models/shelf.prim.ron",
        &prim("Box(size: (1.6, 0.03, 0.34))", "(200, 70, 50, 255)", ""),
    );
    write(
        &dir,
        "assets/shared/models/ground.prim.ron",
        &prim("Plane(size: (10.0, 10.0))", "(150, 160, 120, 255)", ""),
    );
    write(&dir, "assets/manifest.toml", &manifest);
    dir
}

fn stone(model: &str, pos: [f32; 3], extra: &str) -> String {
    let [x, y, z] = pos;
    format!(
        "(name: \"{model}\", transform: (pos: ({x:?}, {y:?}, {z:?}), {STILL}), \
         model: Some((path: \"models/{model}\", material: Some(\"materials/stone\"))){extra})"
    )
}

fn scene(camera: &str, extra_env: &str, entities: &[String]) -> String {
    let [r, g, b] = CLEAR;
    format!(
        "(version: 11, name: \"relief\", environment: (clear: ({r}, {g}, {b}), camera: {camera}, \
         light: (dir: (0.55, -0.6, 0.6), color: (255, 244, 225), ambient: 0.35, \
         ambient_color: (190, 200, 230)){extra_env}), entities: [{}])",
        entities.join(", ")
    )
}

/// The picture of `name`, or `None` without a GPU.
fn shot(project: &Path, name: &str, text: &str) -> Option<(u32, u32, Vec<u8>)> {
    let file = format!("scenes/{name}.scene.ron");
    write(project, &file, text);
    let out = root().join(format!("target/evidence/relief/{name}.png"));
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["scene", "shot", &file, "--size", &format!("{W}x{H}")])
        .args(["--out", out.to_str().unwrap()])
        .args(["--project", project.to_str().unwrap()])
        .current_dir(root())
        .env_remove("TRINO_PROJECT")
        // Lavapipe filters 8-bit textures in bytes unless told not to, which
        // moves the slopes a normal is derived from (the goldens' limits hold
        // without it). Other drivers don't read this.
        .env("GALLIVM_PERF", "no_aos_sampling")
        .output()
        .expect("spawn xtask");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    if !o.status.success() && said.contains("no GPU") {
        assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{said}");
        return None;
    }
    assert!(o.status.success(), "{said}");
    Some(read_png(&out).unwrap())
}

/// The last row of each column of `columns` that is ground in shadow: greener
/// than the stone, darker than the lit grass.
fn shadow_edge((w, h, rgba): &(u32, u32, Vec<u8>), columns: std::ops::Range<u32>) -> Vec<u32> {
    columns
        .map(|x| {
            (0..*h)
                .rev()
                .find(|y| {
                    let p = &rgba[((y * w + x) * 4) as usize..][..3];
                    p[1] < 70 && p[1] > p[2].saturating_add(4)
                })
                .unwrap_or(0)
        })
        .collect()
}

/// The first row of each column of `columns` that is not the sky.
fn outline((w, h, rgba): &(u32, u32, Vec<u8>), columns: std::ops::Range<u32>) -> Vec<u32> {
    columns
        .map(|x| {
            (0..*h)
                .find(|y| {
                    let p = &rgba[((y * w + x) * 4) as usize..][..3];
                    p.iter().zip(CLEAR).any(|(&a, b)| a.abs_diff(b) > 4)
                })
                .unwrap_or(*h)
        })
        .collect()
}

/// The first column of each row of `rows` that is not the sky.
fn left_outline((w, _h, rgba): &(u32, u32, Vec<u8>), rows: std::ops::Range<u32>) -> Vec<u32> {
    rows.map(|y| {
        (0..*w)
            .find(|x| {
                let p = &rgba[((y * w + x) * 4) as usize..][..3];
                p.iter().zip(CLEAR).any(|(&a, b)| a.abs_diff(b) > 4)
            })
            .unwrap_or(*w)
    })
    .collect()
}

fn spread(rows: &[u32]) -> u32 {
    rows.iter().max().unwrap() - rows.iter().min().unwrap()
}

/// Peak-to-peak spread of `xs` around their least-squares straight line: at
/// most ~1 pixel on a rasterized ruler-straight edge (tilted or upright), and
/// several pixels where stones notch the silhouette.
fn line_spread(xs: &[u32], limit: u32) -> f32 {
    assert!(
        xs.iter().all(|&x| x < limit),
        "a row missed the silhouette: {xs:?}"
    );
    let n = xs.len() as f64;
    let mx = (n - 1.0) * 0.5;
    let my = xs.iter().map(|&v| v as f64).sum::<f64>() / n;
    let (mut num, mut den) = (0.0, 0.0);
    for (i, &v) in xs.iter().enumerate() {
        let dx = i as f64 - mx;
        num += dx * (v as f64 - my);
        den += dx * dx;
    }
    let slope = if den > 0.0 { num / den } else { 0.0 };
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for (i, &v) in xs.iter().enumerate() {
        let r = v as f64 - (my + slope * (i as f64 - mx));
        lo = lo.min(r);
        hi = hi.max(r);
    }
    (hi - lo) as f32
}

fn differing(a: &(u32, u32, Vec<u8>), b: &(u32, u32, Vec<u8>)) -> usize {
    a.2.as_chunks::<4>()
        .0
        .iter()
        .zip(b.2.as_chunks::<4>().0)
        .filter(|(p, q)| p.iter().zip(*q).any(|(x, y)| x.abs_diff(*y) > 12))
        .count()
}

#[test]
fn the_stones_break_the_outline_and_cut_what_is_pushed_into_them() {
    let dir = project("relief-shots");
    // A hard, fine map: the shadow's edge shows what the top's does.
    let shadows = ", shadows: Some((tier_max: Map, softness: 0, map_size: 4096, distance: 8.0))";
    let casts = ", shadow: Some((cast: Mesh))";
    let receives = ", shadow: Some((cast: None, receive: true))";

    type View<'a> = (
        &'a str,
        &'a str,
        &'a str,
        Box<dyn Fn(&str) -> Vec<String> + 'a>,
    );
    let views: Vec<View> = vec![
        (
            "corner",
            "(eye: (1.7, 1.9, -1.9), target: (0.35, 1.1, -0.35), fov: 45.0)",
            "",
            Box::new(|s| vec![stone(&format!("block{s}"), [0.0; 3], "")]),
        ),
        (
            "wall-top",
            "(eye: (0.0, 0.9, -2.2), target: (0.0, 1.15, 0.0), fov: 45.0)",
            "",
            Box::new(|s| vec![stone(&format!("wall{s}"), [0.0; 3], "")]),
        ),
        (
            "column",
            "(eye: (1.2, 1.5, -1.9), target: (0.0, 1.5, 0.0), fov: 45.0)",
            "",
            Box::new(|s| vec![stone(&format!("column{s}"), [0.0; 3], "")]),
        ),
        (
            "shadow",
            "(eye: (1.1, 2.4, 3.2), target: (1.1, 0.0, 1.2), fov: 30.0)",
            shadows,
            Box::new(|s| {
                vec![
                    stone(&format!("wall{s}"), [0.0; 3], casts),
                    format!("(name: \"ground\", model: Some((path: \"models/ground\")){receives})"),
                ]
            }),
        ),
        (
            "grazing",
            "(eye: (-2.1, 1.0, -0.55), target: (0.2, 0.9, -0.15), fov: 45.0)",
            "",
            Box::new(|s| vec![stone(&format!("wall{s}"), [0.0; 3], "")]),
        ),
        (
            "grazing-parallax",
            "(eye: (-2.1, 1.0, -0.55), target: (0.2, 0.9, -0.15), fov: 45.0)",
            "",
            Box::new(|s| {
                let wall = stone(&format!("wall{s}"), [0.0; 3], "");
                vec![wall.replace("materials/stone", "materials/deep")]
            }),
        ),
        (
            "object",
            "(eye: (-1.4, 1.75, -1.0), target: (-1.1, 1.02, -0.22), fov: 38.0)",
            "",
            Box::new(|s| {
                vec![
                    stone(&format!("wall{s}"), [0.0; 3], ""),
                    format!(
                        "(name: \"shelf\", transform: (pos: (-0.7, 1.04, -0.32), {STILL}), \
                         model: Some((path: \"models/shelf\")))"
                    ),
                ]
            }),
        ),
    ];

    let goldens = Goldens::new(root(), "pc");
    for (name, camera, env, entities) in &views {
        let with = shot(&dir, name, &scene(camera, env, &entities("")));
        let flat = shot(
            &dir,
            &format!("{name}-flat"),
            &scene(camera, env, &entities("_flat")),
        );
        let (Some(with), Some(flat)) = (with, flat) else {
            return;
        };
        let moved = differing(&with, &flat);
        assert!(moved > 300, "{name}: only {moved} pixels differ");
        match *name {
            // The upright outer corner against the sky: one tilted straight
            // edge without the strip, notched by the courses with it.
            "corner" => {
                let rows = 135..275;
                let (a, b) = (
                    line_spread(&left_outline(&with, rows.clone()), W),
                    line_spread(&left_outline(&flat, rows), W),
                );
                assert!(b <= 1.2, "the flat corner is not straight: {b:.2} px");
                assert!(a >= 4.0, "the corner's outline is not broken: {a:.2} px");
            }
            // The upright column side against the sky (camera level at y = 1.5).
            "column" => {
                let rows = H / 3..2 * H / 3;
                let (with_x, flat_x) =
                    (left_outline(&with, rows.clone()), left_outline(&flat, rows));
                let (a, b) = (line_spread(&with_x, W), line_spread(&flat_x, W));
                assert!(
                    spread(&flat_x) <= 1 && b <= 1.2,
                    "the flat column is not straight: {} cols ({b:.2} px)",
                    spread(&flat_x)
                );
                assert!(a >= 3.0, "the column's outline is not broken: {a:.2} px");
            }
            // The top edge against the sky: a ruler without the strip.
            "wall-top" => {
                let columns = W / 3..2 * W / 3;
                let (a, b) = (
                    spread(&outline(&with, columns.clone())),
                    spread(&outline(&flat, columns)),
                );
                assert!(b <= 1, "the flat top is not straight: {b} rows");
                assert!(a >= 4, "the top's outline is not broken: {a} rows");
                // A parallax on the material keeps the strip's outline: the
                // march takes nothing off it.
                let walls: Vec<String> = entities("")
                    .iter()
                    .map(|e| e.replace("materials/stone", "materials/deep"))
                    .collect();
                let text = scene(camera, env, &walls);
                let deep = shot(&dir, "wall-top-parallax", &text).expect("a GPU, as above");
                assert_eq!(
                    outline(&deep, 0..W),
                    outline(&with, 0..W),
                    "a parallax moved the strip's outline"
                );
            }
            // The top edge's shadow on the ground, as broken as the edge.
            "shadow" => {
                let columns = W / 3..2 * W / 3;
                let (a, b) = (
                    spread(&shadow_edge(&with, columns.clone())),
                    spread(&shadow_edge(&flat, columns)),
                );
                assert!(b <= 1, "the flat shadow's edge is not straight: {b} rows");
                assert!(a >= 3, "the shadow does not follow the outline: {a} rows");
            }
            "grazing" => {
                goldens.check("relief_grazing", &with).unwrap();
            }
            "grazing-parallax" => {
                goldens.check("relief_grazing_parallax", &with).unwrap();
            }
            "object" => {
                goldens.check("relief_object_in_wall", &with).unwrap();
            }
            _ => {}
        }
    }
}

#[test]
fn model_inspect_counts_the_strip() {
    let dir = project("relief-inspect");
    let inspect = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["model", "inspect"])
            .args(args)
            .args(["--project", dir.to_str().unwrap()])
            .current_dir(root())
            .env_remove("TRINO_PROJECT")
            .output()
            .expect("spawn xtask");
        assert!(
            o.status.success(),
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    let r: serde_json::Value = serde_json::from_str(&inspect(&["models/block", "--json"])).unwrap();
    let edges = &r["relief_edges"];
    let (added, without) = (
        edges["added_triangles"].as_u64().unwrap(),
        edges["triangles_without"].as_u64().unwrap(),
    );
    assert_eq!(without, 12, "a box");
    assert!(added > 500, "{r}");
    assert_eq!(edges["divisions"]["pc"], 6);
    assert_eq!(edges["divisions"]["n64"], 0);
    assert!(
        (edges["depth_m"].as_f64().unwrap() - 0.06).abs() < 1e-4,
        "{r}"
    );
    let text = inspect(&["models/block"]);
    assert!(
        text.contains(&format!("relief edges: +{added} triangles")),
        "{text}"
    );
    let flat = inspect(&["models/block_flat", "--json"]);
    let flat: serde_json::Value = serde_json::from_str(&flat).unwrap();
    assert!(flat["relief_edges"].is_null(), "{flat}");
    // The N64's line is the N64's mesh, which has no strip unless named.
    assert_eq!(r["n64_draw_us"], flat["n64_draw_us"], "{r}");
    // A console that names its cuts gets its own count.
    let manifest = dir.join("assets/manifest.toml");
    let before = std::fs::read_to_string(&manifest).unwrap();
    assert_eq!(edges["added_on"], serde_json::json!({}), "{r}");
    let named = before.replace("divisions = 6", "divisions = { pc = 6, n64 = 2 }");
    assert_ne!(named, before);
    std::fs::write(&manifest, named).unwrap();
    let n: serde_json::Value = serde_json::from_str(&inspect(&["models/block", "--json"])).unwrap();
    let on = n["relief_edges"]["added_on"]["n64"].as_u64().unwrap();
    assert!(on > 100 && on < added, "{n}");
    let text = inspect(&["models/block"]);
    assert!(
        text.contains(&format!("on the n64: +{on} triangles")),
        "{text}"
    );
    std::fs::write(&manifest, before).unwrap();
    // A closed box with no socket: `model inspect` says its ends move in.
    let warnings = r["warnings"].to_string();
    assert!(warnings.contains("groove"), "{warnings}");
}

/// A skinned model's strip carries no march weights (ADR 0124 §6): `model
/// inspect` says it tears when the material that moves it has a `parallax`,
/// and says nothing for one without.
#[test]
fn model_inspect_warns_of_a_skinned_strip_under_a_parallax() {
    let dir = project("relief-skinned");
    let body = "assets/shared/models/lamplighter/lamplighter.glb";
    std::fs::copy(root().join(body), dir.join("assets/shared/models/body.glb")).unwrap();
    let manifest = dir.join("assets/manifest.toml");
    let mut text = std::fs::read_to_string(&manifest).unwrap();
    for (name, material) in [("deep", "deep"), ("plain", "stone")] {
        text += &format!(
            "\n[models.body_{name}]\nfile = \"models/body.glb\"\ntexture = \"sprites/stone_c\"\n\
             platforms = [\"pc\"]\nskinning = \"smooth4\"\n\
             relief_edges = {{ material = \"materials/{material}\", width = 0.01, divisions = 1 }}\n"
        );
    }
    std::fs::write(&manifest, text).unwrap();
    let warned = |model: &str| {
        let o = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["model", "inspect", model, "--json", "--project"])
            .arg(&dir)
            .current_dir(root())
            .env_remove("TRINO_PROJECT")
            .output()
            .expect("spawn xtask");
        let v: serde_json::Value = serde_json::from_slice(&o.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&o.stderr)));
        assert!(!v["relief_edges"].is_null(), "{model} has no strip: {v}");
        v["warnings"].to_string().contains("no march weights")
    };
    assert!(warned("models/body_deep"));
    assert!(!warned("models/body_plain"));
}
