//! Data maps (issue #365, ADR 0121) through the bake: `kind` picks the
//! format, how it is measured and how its smaller levels are averaged; the
//! loader gives back what the renderer needs, with and without BC; the
//! consoles hold none, and a color bakes as it did.

use std::path::{Path, PathBuf};

use trino_asset_pipeline::texture::{self, BcFormat, TexKind, angle_error, ktx2, make};
use trino_asset_pipeline::{
    BakeOptions, LoadedSprite, Manifest, Platform, bake_all, bake_with_options, load_dir,
};
use trino_core::asset_id;
use trino_core::mip::{MipAlpha, decode_normal};

const SIDE: u32 = 128;

fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(rgba).unwrap();
}

/// A cell's own number, 0..=1.
fn hash(x: u32, y: u32, seed: u32) -> f32 {
    let mut v = x
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add(y.wrapping_mul(0x85EB_CA77))
        ^ seed.wrapping_mul(0xC2B2_AE3D);
    v = (v ^ (v >> 15)).wrapping_mul(0x2C1B_3C6D);
    v ^= v >> 12;
    (v & 0xFFFF) as f32 / 65535.0
}

/// Smooth noise of `cells` a side, which tiles.
fn noise(x: u32, y: u32, cells: u32, seed: u32) -> f32 {
    let at = |v: u32| {
        let f = v as f32 * cells as f32 / SIDE as f32;
        let t = f.fract();
        (f as u32, t * t * (3.0 - 2.0 * t))
    };
    let ((cx, tx), (cy, ty)) = (at(x), at(y));
    let h = |i: u32, j: u32| hash((cx + i) % cells, (cy + j) % cells, seed);
    let top = h(0, 0) + (h(1, 0) - h(0, 0)) * tx;
    let low = h(0, 1) + (h(1, 1) - h(0, 1)) * tx;
    top + (low - top) * ty
}

/// Rough plaster: four octaves of noise, the last a texel wide.
fn plaster(x: u32, y: u32) -> f32 {
    [(4, 0.5), (16, 0.3), (48, 0.15), (128, 0.05)]
        .iter()
        .map(|(cells, a)| noise(x, y, *cells, *cells) * a)
        .sum()
}

/// Bricks with mortar 1 cm deep and plaster's grain on them.
fn bricks(x: u32, y: u32) -> f32 {
    let row = y / 16;
    let (bx, by) = ((x + (row % 2) * 16) % 32, y % 16);
    let edge = (bx.min(31 - bx) as f32 / 3.0).min(by.min(15 - by) as f32 / 3.0);
    edge.min(1.0) * 0.8 + 0.2 * plaster(x, y)
}

fn gray(f: impl Fn(u32, u32) -> f32) -> make::Gray {
    let at = |i: u32| f(i % SIDE, i / SIDE);
    make::Gray {
        width: SIDE,
        height: SIDE,
        bits: 16,
        values: (0..SIDE * SIDE).map(at).collect(),
    }
}

fn picture(f: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    (0..SIDE * SIDE)
        .flat_map(|i| f(i % SIDE, i / SIDE))
        .collect()
}

fn byte(v: f32) -> u8 {
    (v * 255.0 + 0.5) as u8
}

fn normal_map() -> Vec<u8> {
    make::normal_from_height(&gray(bricks), 0.01, 0.5, true)
}

fn orm_map() -> Vec<u8> {
    picture(|x, y| {
        let h = bricks(x, y);
        // Its grain isn't all the height's, and a rivet of metal here and
        // there.
        let rough = 0.9 - 0.3 * h - 0.25 * noise(x, y, 32, 9);
        let metal = if (x % 32).abs_diff(16) + (y % 32).abs_diff(16) < 4 {
            1.0
        } else {
            0.0
        };
        [byte(0.4 + 0.6 * h), byte(rough), byte(metal), 255]
    })
}

fn height_map() -> Vec<u8> {
    picture(|x, y| {
        let h = byte(bricks(x, y));
        [h, h, h, 255]
    })
}

fn color_map() -> Vec<u8> {
    picture(|x, y| {
        let h = bricks(x, y);
        [byte(0.3 + 0.5 * h), byte(0.2 + 0.3 * h), byte(0.2), 255]
    })
}

const COLOR: &str = "version = 1\n[sprites.wall]\nfile = \"sprites/wall.png\"\nmipmaps = true\n\
     formats = { n64 = \"RGBA5551\", web = \"KTX2-UASTC\" }\n";
const MAPS: &str = "[sprites.wall_n]\nfile = \"sprites/wall_n.png\"\nkind = \"normal\"\n\
     [sprites.wall_orm]\nfile = \"sprites/wall_orm.png\"\nkind = \"orm\"\n\
     [sprites.wall_h]\nfile = \"sprites/wall_h.png\"\nkind = \"height\"\n\
     [sprites.wall_m]\nfile = \"sprites/wall_h.png\"\nkind = \"mask\"\n\
     [sprites.wall_r]\nfile = \"sprites/wall_r.png\"\nkind = \"mask\"\n";

fn project(dir: &Path, manifest: &str) -> PathBuf {
    let root = dir.join("assets");
    let sprites = root.join("shared/sprites");
    for (name, rgba) in [
        ("wall", color_map()),
        ("wall_n", normal_map()),
        ("wall_orm", orm_map()),
        ("wall_h", height_map()),
        ("wall_r", picture(|x, y| [byte(bricks(x, y)), 0, 0, 255])),
    ] {
        write_png(&sprites.join(format!("{name}.png")), SIDE, SIDE, &rgba);
    }
    std::fs::write(root.join("manifest.toml"), manifest).unwrap();
    root
}

fn sprite<'a>(all: &'a [LoadedSprite], name: &str) -> &'a LoadedSprite {
    let id = asset_id(name);
    all.iter()
        .find(|s| s.id == id)
        .unwrap_or_else(|| panic!("{name} is not there"))
}

#[test]
fn each_kind_gets_its_format_its_chain_and_its_pixels_back() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path(), &format!("{COLOR}{MAPS}"));
    let out = dir.path().join("pc");
    bake_all(&root, Platform::Pc, &out).unwrap_or_else(|e| panic!("{e}"));
    let loaded = load_dir(&out, None).unwrap().sprites;
    for (name, format, mean, tag) in [
        ("sprites/wall_n", BcFormat::Bc5, MipAlpha::Normal, b"TSPN"),
        ("sprites/wall_orm", BcFormat::Bc7, MipAlpha::Linear, b"TSPL"),
        ("sprites/wall_h", BcFormat::Bc4, MipAlpha::Linear, b"TSPL"),
        // (A gray control weighs three slots: BC4 would keep the first.)
        ("sprites/wall_m", BcFormat::Bc7, MipAlpha::Linear, b"TSPL"),
        ("sprites/wall_r", BcFormat::Bc4, MipAlpha::Linear, b"TSPL"),
    ] {
        let s = sprite(&loaded, name);
        assert!(s.mipmaps, "{name}: a data map has its levels");
        assert_eq!(s.mip_alpha, mean, "{name}");
        let master = std::fs::read(out.join(format!("{:08x}.sprite", s.id))).unwrap();
        assert_eq!(&master[..4], tag, "{name}");
        let c = s.compressed.as_ref().unwrap();
        assert_eq!(c.format, format, "{name}");
        assert_eq!(c.data.len() as u64, format.chain_bytes(SIDE, SIDE));
    }
    let got = sprite(&loaded, "sprites/wall_m").pc_pixels();
    let (want, got) = (height_map(), got.as_chunks::<4>().0);
    for (want, got) in want.as_chunks::<4>().0.iter().zip(got) {
        assert!(
            (0..3).all(|c| want[c].abs_diff(got[c]) < 24),
            "{want:?} {got:?}"
        );
    }
    // The blocks of every level of the normal map stay directions: close to
    // the chain a GPU without BC makes from the master.
    let n = sprite(&loaded, "sprites/wall_n");
    let mut plain = n.rgba.clone();
    plain.resize(trino_core::mip::rgba8_chain_bytes(SIDE, SIDE), 0);
    assert!(trino_core::mip::fill_rgba8_chain_with(
        &mut plain,
        SIDE,
        SIDE,
        n.mip_alpha
    ));
    let (mut at, mut side) = (0, SIDE);
    for level in n.compressed_levels().unwrap() {
        let bytes = (side * side * 4) as usize;
        let got = BcFormat::Bc5.decode(side, side, level).unwrap();
        let e = angle_error(&plain[at..at + bytes], &got);
        // `auto` judges the first level, as it does a color's. A smaller one
        // packs the same bricks in fewer blocks, each with the same eight
        // steps, so its limit is wider.
        println!("level {side}: mean {:.2} p99 {:.2}", e.mean, e.p99);
        let wider = if side == SIDE { 1.0 } else { 3.0 };
        assert!(e.mean < wider && e.p99 < 4.0 * wider, "{side}: {e:?}");
        (at, side) = (at + bytes, side / 2);
    }
    // And without BC the pixels are what the blocks hold.
    let e = angle_error(&n.rgba, &n.pc_pixels());
    assert!(e.mean < 1.0, "{e:?}");
}

#[test]
fn the_web_holds_them_as_linear_uastc() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path(), &format!("{COLOR}{MAPS}"));
    let out = dir.path().join("web");
    bake_all(&root, Platform::Web, &out).unwrap_or_else(|e| panic!("{e}"));
    let loaded = load_dir(&out, None).unwrap().sprites;
    let file =
        |name: &str| std::fs::read(out.join(format!("{:08x}.ktx2", asset_id(name)))).unwrap();
    let color = file("sprites/wall");
    assert!(!ktx2::parse(&color).unwrap().linear, "a color is sRGB");
    for (name, mean) in [
        ("sprites/wall_n", MipAlpha::Normal),
        ("sprites/wall_orm", MipAlpha::Linear),
        ("sprites/wall_h", MipAlpha::Linear),
    ] {
        let info = ktx2::parse(&file(name)).unwrap();
        assert!(info.linear, "{name}");
        assert_eq!(info.mode, ktx2::Ktx2Mode::Uastc, "{name}");
        assert_eq!(info.levels, 6, "{name}: 128 down to 4");
        assert_eq!(sprite(&loaded, name).mip_alpha, mean, "{name}");
    }
    let got = ktx2::decode(&file("sprites/wall_n")).unwrap();
    let e = angle_error(&normal_map(), &got);
    assert!(e.mean < 2.0 && e.p99 < 8.0, "{e:?}");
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
fn a_console_bakes_as_if_there_were_no_maps() {
    let dir = tempfile::tempdir().unwrap();
    for platform in [Platform::N64, Platform::N3ds] {
        let baked = |name: &str, manifest: &str| {
            let root = project(&dir.path().join(name), manifest);
            let out = dir.path().join(name).join(platform.key());
            bake_all(&root, platform, &out).unwrap();
            files(&out)
        };
        let plain = baked("plain", COLOR);
        let with = baked("with", &format!("{COLOR}{MAPS}"));
        assert!(!plain.is_empty());
        assert!(plain == with, "{platform:?}");
    }
    // On the PC the color beside its maps keeps its bytes.
    let pc = |name: &str| {
        let out = dir.path().join(name).join("pc");
        bake_all(&dir.path().join(name).join("assets"), Platform::Pc, &out).unwrap();
        let id = format!("{:08x}", asset_id("sprites/wall"));
        let mut all = files(&out);
        // (Beside them, what the N64 draws: for that profile alone.)
        all.retain(|(n, _)| n.starts_with(&id) && !n.ends_with(".graded.sprite"));
        all
    };
    let (plain, with) = (pc("plain"), pc("with"));
    assert!(plain.len() >= 2 && plain == with);
}

#[test]
fn the_baked_light_is_the_maps_and_only_the_consoles_have_it() {
    let dir = tempfile::tempdir().unwrap();
    let light = "bake_light = { normal = \"sprites/wall_n\", orm = \"sprites/wall_orm\", \
                 dir = [0.5, 1.0, 0.8], ambient = 0.4 }\n";
    let root = project(dir.path(), &format!("{COLOR}{light}{MAPS}"));
    let manifest = Manifest::load(&root.join("manifest.toml")).unwrap();
    let decl = &manifest.sprites["wall"];
    let n64 = manifest
        .console_color(&root, Platform::N64, decl)
        .unwrap()
        .rgba;
    let plain = color_map();
    // A texel leaning to the light is brighter than one leaning away, and
    // both keep the hue.
    let (normal, mut lit, mut dark) = (normal_map(), (0.0, 0), (0.0, 0));
    let px = |v: &[u8], i: usize| [v[i * 4], v[i * 4 + 1], v[i * 4 + 2]].map(f64::from);
    for i in 0..(SIDE * SIDE) as usize {
        let n = decode_normal([normal[i * 4], normal[i * 4 + 1]]);
        let (was, is) = (px(&plain, i)[0], px(&n64, i)[0]);
        let side = match n[1] {
            y if y > 0.3 => &mut lit,
            y if y < -0.3 => &mut dark,
            _ => continue,
        };
        *side = (side.0 + is / was, side.1 + 1);
    }
    let (lit, dark) = (lit.0 / lit.1 as f64, dark.0 / dark.1 as f64);
    assert!(lit > dark * 1.3, "{lit} over {dark}");
    // The PC's picture is the master, and its N64 profile draws the N64's.
    let out = dir.path().join("pc");
    bake_all(&root, Platform::Pc, &out).unwrap();
    let loaded = load_dir(&out, None).unwrap().sprites;
    let wall = sprite(&loaded, "sprites/wall");
    assert!(wall.rgba == plain);
    assert!(wall.pixels_for(Platform::N64) == n64);
    assert!(wall.pixels_for(Platform::Pc) == plain);
    // So does a package made for it, which ships the blocks and no master.
    let out = dir.path().join("package");
    let opts = BakeOptions::for_pc_package("n64", 2);
    bake_with_options(&root, Platform::Pc, &out, opts).unwrap();
    let loaded = load_dir(&out, None).unwrap().sprites;
    let wall = sprite(&loaded, "sprites/wall");
    assert!(wall.rgba.is_empty() && wall.compressed.is_some());
    assert!(wall.pixels_for(Platform::N64) == n64);
    // A twin of another size is refused.
    let twin = std::fs::read_dir(&out).unwrap().flatten().map(|f| f.path());
    let twin = { twin }
        .find(|p| p.to_string_lossy().ends_with(".graded.sprite"))
        .expect("the twin");
    let bytes = std::fs::read(&twin).unwrap();
    std::fs::write(&twin, &bytes[..bytes.len() - 4]).unwrap();
    assert!(load_dir(&out, None).is_err_and(|e| e.contains("N64 twin")));
    // A console's own bake, which its shots draw, has the light too.
    for platform in [Platform::N64, Platform::N3ds] {
        let out = dir.path().join(platform.key());
        bake_all(&root, platform, &out).unwrap();
        let loaded = load_dir(&out, None).unwrap().sprites;
        assert!(sprite(&loaded, "sprites/wall").rgba == n64, "{platform:?}");
    }
}

/// A flat texel has no slope either way: 128 stays, and a flipped map flipped
/// again is the map.
#[test]
fn flipping_green_keeps_a_flat_texel_flat() {
    let mut map: Vec<u8> = (0..=255u8).flat_map(|g| [128, g, 255, 255]).collect();
    texture::flip_green(&mut map);
    assert_eq!(map[128 * 4 + 1], 128);
    for g in 1..=255usize {
        let (was, is) = (decode_normal([128, g as u8]), map[g * 4 + 1]);
        assert_eq!(decode_normal([128, is])[1], -was[1], "{g}");
    }
    assert_eq!(map[1], 255, "0 and 1 are both -1");
}

/// 1024 x 1024: a color, a normal, a packed map and a height are 4.7 MiB with
/// their levels; at 512, 1.2. (The issue's two numbers.)
#[test]
fn a_set_weighs_what_the_issue_says() {
    let set = [BcFormat::Bc7, BcFormat::Bc5, BcFormat::Bc7, BcFormat::Bc4];
    let mib = |side| {
        let bytes: u64 = set.iter().map(|f| f.chain_bytes(side, side)).sum();
        bytes as f64 / (1024.0 * 1024.0)
    };
    assert!((mib(1024) - 4.67).abs() < 0.01, "{}", mib(1024));
    assert!((mib(512) - 1.17).abs() < 0.01, "{}", mib(512));
    // And the report counts every level of each.
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path(), &format!("{COLOR}{MAPS}"));
    let report = texture::report_project(&root, &[Platform::Pc, Platform::N64]).unwrap();
    let of = |name: &str, platform: Platform| {
        let t = report.iter().find(|t| t.logical == name).unwrap();
        let r = t.platforms.iter().find(|(p, _)| *p == platform)?;
        Some(r.1.as_ref().unwrap())
    };
    for (name, format, kind) in [
        ("sprites/wall_n", BcFormat::Bc5, TexKind::Normal),
        ("sprites/wall_orm", BcFormat::Bc7, TexKind::Orm),
        ("sprites/wall_h", BcFormat::Bc4, TexKind::Height),
    ] {
        let r = of(name, Platform::Pc).unwrap();
        assert_eq!((r.format.as_str(), r.kind), (format.name(), kind));
        assert_eq!(r.bytes, format.chain_bytes(SIDE, SIDE), "{name}");
        assert!(r.warnings().is_empty(), "{name}: {:?}", r.warnings());
    }
    let n64 = of("sprites/wall_n", Platform::N64);
    assert!(n64.is_none(), "no console holds a normal map");
    assert!(of("sprites/wall", Platform::N64).is_some());
}

/// The tables of ADR 0121: how far each format bends each fixture's
/// directions, and what it leaves of a packed map's worst channel and of a
/// height. `cargo test -p trino-asset-pipeline --test data_textures --
/// --ignored --nocapture`.
#[test]
#[ignore = "prints a table"]
fn angle_table() {
    let scratched = |x: u32, y: u32| {
        let line = (x * 3 + y) % 37 < 2;
        plaster(x, y) * 0.5 + if line { 0.0 } else { 0.5 }
    };
    let fixtures = [
        ("plaster, 2 mm over 0.5 m", gray(plaster), 0.002),
        ("plaster, 20 mm over 0.5 m", gray(plaster), 0.02),
        ("bricks, 10 mm over 0.5 m", gray(bricks), 0.01),
        ("scratches, 4 mm over 0.5 m", gray(scratched), 0.004),
        ("white noise, 5 mm", gray(|x, y| hash(x, y, 3)), 0.005),
    ];
    for (name, height, span) in fixtures {
        let rgba = make::normal_from_height(&height, span, 0.5, true);
        println!("{name}: steepest {:.0} degrees", make::steepest(&rgba));
        let all = texture::candidates(
            Platform::Pc,
            (texture::Source::Sprite, TexKind::Normal),
            SIDE,
            SIDE,
            &rgba,
        );
        let web = texture::candidates(
            Platform::Web,
            (texture::Source::Sprite, TexKind::Normal),
            SIDE,
            SIDE,
            &rgba,
        );
        for c in all.into_iter().chain(web) {
            if let Some(a) = c.angle {
                println!("  {:<12} mean {:.2} p99 {:.2}", c.format, a.mean, a.p99);
            }
        }
    }
    let flat = |v: f32| move |_: u32, _: u32| v;
    let rock = |x: u32, y: u32| 0.9 - 0.3 * plaster(x, y);
    let grain = |x: u32, y: u32| 0.9 - 0.6 * noise(x, y, 64, 9);
    let fine = |x: u32, y: u32| 0.9 - 0.25 * noise(x, y, 32, 9) - 0.3 * bricks(x, y);
    let rust = |x: u32, y: u32| (noise(x, y, 12, 5) * 6.0 - 2.5).clamp(0.0, 1.0);
    let occluded = |x: u32, y: u32| 0.4 + 0.6 * bricks(x, y);
    type Of<'a> = &'a dyn Fn(u32, u32) -> f32;
    let packed: [(&str, [Of; 3]); 5] = [
        ("plaster, no metal", [&plaster, &rock, &flat(0.0)]),
        (
            "bricks, a grain apart, no metal",
            [&occluded, &fine, &flat(0.0)],
        ),
        (
            "bricks, a strong grain apart, no metal",
            [&occluded, &grain, &flat(0.0)],
        ),
        ("rusty iron, flat roughness", [&occluded, &flat(0.5), &rust]),
        (
            "rusty iron, a strong grain apart",
            [&occluded, &grain, &rust],
        ),
    ];
    for (name, h) in [
        ("plaster", gray(plaster)),
        ("bricks", gray(bricks)),
        ("scratches", gray(scratched)),
    ] {
        let rgba = picture(|x, y| {
            let h = byte(h.values[(y * SIDE + x) as usize]);
            [h, h, h, 255]
        });
        println!("height, {name}");
        for platform in [Platform::Pc, Platform::Web] {
            let kind = (texture::Source::Sprite, TexKind::Height);
            for c in texture::candidates(platform, kind, SIDE, SIDE, &rgba) {
                println!("  {:<12} {:?} dB", c.format, c.psnr);
            }
        }
    }
    for (name, [o, r, m]) in packed {
        let rgba = picture(|x, y| [byte(o(x, y)), byte(r(x, y)), byte(m(x, y)), 255]);
        println!("orm, {name}");
        for platform in [Platform::Pc, Platform::Web] {
            let kind = (texture::Source::Sprite, TexKind::Orm);
            for c in texture::candidates(platform, kind, SIDE, SIDE, &rgba) {
                println!("  {:<12} {:?} dB", c.format, c.psnr);
            }
        }
    }
}
