//! Goldens of a palette house on the console looks (issue #367, ADR 0123):
//! the N64 and the 3DS profiles draw each surface's mean color times the
//! tint, as the bake wrote it into the vertices. Two houses, two tints.
//! Regenerate with `TRINO_BLESS=1`.

use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "../../crates/asset-pipeline/tests/common/mod.rs"]
mod common;

use common::{Gltf, write_png};

const MANIFEST: &str = r#"version = 1
[sprites.plaster]
file = "sprites/plaster.png"
palette_only = true
[sprites.tile]
file = "sprites/tile.png"
palette_only = true
[sprites.brick]
file = "sprites/brick.png"
palette_only = true
[palettes.town]
file = "surfaces/town.palette.ron"
[models.house]
file = "models/house.gltf"
palette = "surfaces/town"
"#;

const PALETTE: &str = r##"(
    version: 1,
    span_m: 1.0,
    entries: [
        (index: 0, name: "plaster", color: "sprites/plaster", tint: "walls"),
        (index: 1, name: "tile", color: "sprites/tile"),
        (index: 2, name: "brick", color: "sprites/brick"),
    ],
    tints: [(name: "walls", color: "#e8d9b0")],
)"##;

const SCENE: &str = r##"(
    version: 7,
    name: "houses",
    environment: (
        clear: (40, 60, 90),
        camera: (eye: (0.0, 0.0, -5.0), target: (0.0, 0.0, 0.0), fov: 45.0),
        light: (dir: (0.0, 0.0, 1.0), color: (0, 0, 0), ambient: 1.0,
                ambient_color: (255, 255, 255)),
    ),
    entities: [
        (name: "sand", transform: (pos: (-1.15, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
         model: Some((path: "models/house"))),
        (name: "blue", transform: (pos: (1.15, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
         model: Some((path: "models/house",
                      palette_tint: [(tint: "walls", color: "#7090c0")]))),
    ],
)"##;

/// A front 2 wide facing -z: a brick base, a plaster wall over it, a tile
/// gable on top. Each part has its own vertices, so one surface each.
fn write_house(path: &Path) {
    let mut g = Gltf::new();
    let points: [[f32; 2]; 11] = [
        // brick base
        [-1.0, -1.0],
        [1.0, -1.0],
        [1.0, -0.6],
        [-1.0, -0.6],
        // plaster wall
        [-1.0, -0.6],
        [1.0, -0.6],
        [1.0, 0.35],
        [-1.0, 0.35],
        // tile gable
        [-1.0, 0.35],
        [1.0, 0.35],
        [0.0, 1.1],
    ];
    let entry = [2.0f32, 2.0, 2.0, 2.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
    let positions: Vec<f32> = points.iter().flat_map(|c| [c[0], c[1], 0.0]).collect();
    let uvs: Vec<f32> = points.iter().flat_map(|c| [c[0], -c[1]]).collect();
    let p = g.f32s("VEC3", &positions);
    let n = g.f32s("VEC3", &[0.0, 0.0, -1.0].repeat(11));
    let white = g.f32s("VEC4", &[1.0; 44]);
    let uv = g.f32s("VEC2", &uvs);
    let e = g.f32s("SCALAR", &entry);
    // Both windings: whichever faces the camera is drawn.
    let mut indices = Vec::new();
    for [a, b, c] in [[0, 1, 2], [0, 2, 3], [4, 5, 6], [4, 6, 7], [8, 9, 10]] {
        indices.extend([a, b, c, a, c, b]);
    }
    let i = g.u16s("SCALAR", &indices);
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

fn png_pixels(path: &Path) -> (u32, u32, Vec<u8>) {
    let file = std::fs::File::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .expect("a PNG");
    let mut px = vec![0; reader.output_buffer_size().expect("its size")];
    let info = reader.next_frame(&mut px).expect("its pixels");
    let channels = info.color_type.samples();
    let rgb = px[..info.buffer_size()]
        .chunks(channels)
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    (info.width, info.height, rgb)
}

#[test]
fn the_console_looks_draw_a_palette_house_in_its_mean_colors() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let project = root.join("../target/test-projects/palette-house");
    let _ = std::fs::remove_dir_all(&project);
    let assets = project.join("assets");
    for (name, color) in [
        ("plaster", [236, 232, 224, 255]),
        ("tile", [164, 66, 44, 255]),
        ("brick", [124, 92, 72, 255]),
    ] {
        write_png(
            &assets.join(format!("shared/sprites/{name}.png")),
            16,
            16,
            color,
        );
    }
    write_house(&assets.join("shared/models/house.gltf"));
    for (file, text) in [
        (
            "trino.toml",
            "[project]\nname = \"houses\"\ntitle = \"Houses\"\nplatforms = [\"pc\", \"n64\", \"3ds\"]\n[n64]\npackage = \"houses\"\n[3ds]\npackage = \"houses\"\nbin = \"houses\"\n",
        ),
        ("assets/manifest.toml", MANIFEST),
        ("assets/surfaces/town.palette.ron", PALETTE),
        ("scenes/houses.scene.ron", SCENE),
    ] {
        let path = project.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    for platform in ["n64", "3ds"] {
        let shot: PathBuf = project.join(format!("{platform}.png"));
        let o = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["scene", "shot", "scenes/houses.scene.ron"])
            .args(["--platform", platform, "--out"])
            .arg(&shot)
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
        let golden = root.join(format!("../tests/golden/pc/palette_house_{platform}.png"));
        if std::env::var_os("TRINO_BLESS").is_some() {
            std::fs::copy(&shot, &golden).expect("bless");
        }
        let (w, h, got) = png_pixels(&shot);
        let (gw, gh, want) = png_pixels(&golden);
        assert_eq!((w, h), (gw, gh), "{platform}");
        let far = got
            .chunks(3)
            .zip(want.chunks(3))
            .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 3))
            .count();
        assert!(
            far * 500 <= (w * h) as usize,
            "{platform}: {far} of {} pixels off the golden",
            w * h
        );
        // Two tints of one house: the walls differ, the tile roofs do not.
        let at = |x: u32, y: u32| &got[((y * w + x) * 3) as usize..][..3];
        let (left, right) = (w * 3 / 10, w * 7 / 10);
        assert!(
            at(left, h * 11 / 20)[0] > at(right, h * 11 / 20)[0].saturating_add(40),
            "{platform}: the walls: {:?} and {:?}",
            at(left, h * 11 / 20),
            at(right, h * 11 / 20)
        );
    }
}
