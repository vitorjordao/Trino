//! `cargo xtask scene shot` draws a palette model with its surfaces (issue
//! #367, ADR 0123), not with the white it is painted: the tool bakes a
//! project and must give its renderer the palettes as a game's host does.

use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "../../crates/asset-pipeline/tests/common/mod.rs"]
mod common;

use common::{Gltf, write_png};

const MANIFEST: &str = r#"version = 1
[sprites.brick]
file = "sprites/brick.png"
palette_only = true
[palettes.town]
file = "surfaces/town.palette.ron"
[models.wall]
file = "models/wall.gltf"
palette = "surfaces/town"
"#;

const PALETTE: &str = r##"(
    version: 1,
    span_m: 1.0,
    entries: [(index: 0, name: "brick", color: "sprites/brick")],
)"##;

const SCENE: &str = r#"(
    version: 7,
    name: "wall",
    environment: (
        clear: (0, 0, 0),
        camera: (eye: (0.0, 0.0, -3.0), target: (0.0, 0.0, 0.0), fov: 50.0),
        light: (dir: (0.0, 0.0, 1.0), color: (255, 255, 255), ambient: 0.5,
                ambient_color: (255, 255, 255)),
    ),
    entities: [(name: "wall", model: Some((path: "models/wall")))],
)"#;

/// A square of side 2 facing -z, white, every vertex surface 0.
fn write_wall(path: &Path) {
    let mut g = Gltf::new();
    let corners = [[-1.0f32, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
    let positions: Vec<f32> = corners.iter().flat_map(|c| [c[0], c[1], 0.0]).collect();
    let uvs: Vec<f32> = corners.iter().flat_map(|c| [c[0], -c[1]]).collect();
    let p = g.f32s("VEC3", &positions);
    let n = g.f32s("VEC3", &[0.0, 0.0, -1.0].repeat(4));
    let white = g.f32s("VEC4", &[1.0; 16]);
    let uv = g.f32s("VEC2", &uvs);
    let e = g.f32s("SCALAR", &[0.0; 4]);
    // Both windings: whichever faces the camera is drawn.
    let i = g.u16s("SCALAR", &[0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2]);
    g.write(
        path,
        &format!(
            r#""scene": 0, "scenes": [{{"nodes": [0]}}], "nodes": [{{"mesh": 0}}],
"meshes": [{{"primitives": [{{"attributes":
  {{"POSITION": {p}, "NORMAL": {n}, "COLOR_0": {white}, "TEXCOORD_0": {uv}, "_ENTRY": {e}}},
  "indices": {i}}}]}}]"#
        ),
    );
}

#[test]
fn scene_shot_draws_a_palette_models_surfaces() {
    let project =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/test-projects/palette-shot");
    let _ = std::fs::remove_dir_all(&project);
    let assets = project.join("assets");
    write_png(
        &assets.join("shared/sprites/brick.png"),
        16,
        16,
        [180, 60, 30, 255],
    );
    write_wall(&assets.join("shared/models/wall.gltf"));
    for (file, text) in [
        (
            "trino.toml",
            "[project]\nname = \"wall\"\ntitle = \"Wall\"\nplatforms = [\"pc\"]\n",
        ),
        ("assets/manifest.toml", MANIFEST),
        ("assets/surfaces/town.palette.ron", PALETTE),
        ("scenes/wall.scene.ron", SCENE),
    ] {
        let path = project.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let shot = project.join("wall.png");
    let o = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["scene", "shot", "scenes/wall.scene.ron", "--out"])
        .arg(&shot)
        .args(["--size", "64x64"])
        .current_dir(&project)
        .env_remove("TRINO_PROJECT")
        .output()
        .expect("spawn xtask");
    let said = [&o.stdout[..], &o.stderr[..]].concat();
    let said = String::from_utf8_lossy(&said);
    if !o.status.success() && said.contains("no GPU") {
        assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{said}");
        return;
    }
    assert!(o.status.success(), "{said}");
    let file = std::fs::File::open(&shot).expect("the shot");
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .expect("a PNG");
    let mut px = vec![0; reader.output_buffer_size().expect("its size")];
    let info = reader.next_frame(&mut px).expect("its pixels");
    let (w, h) = (info.width as usize, info.height as usize);
    let channels = info.color_type.samples();
    // The wall's middle: brick red, not the gray its white vertices make.
    let at = (h / 2 * w + w / 2) * channels;
    let [r, g, b] = [px[at], px[at + 1], px[at + 2]];
    assert!(
        r > 90 && r > g.saturating_add(40) && r > b.saturating_add(60),
        "the middle is ({r}, {g}, {b})"
    );
}
