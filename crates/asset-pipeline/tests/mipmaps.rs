//! `mipmaps = true` (Bongo-Kart #178) through the bake: the PC's `TSPM`
//! master and BC chain, the Web's KTX2 levels, the loader's levels, and
//! the size rule (powers of two). The consoles' bakes don't change.

use std::path::{Path, PathBuf};

use trino_asset_pipeline::texture::{self, BcFormat};
use trino_asset_pipeline::{Platform, bake_all, load_dir};
use trino_core::asset_id;

const SIDE: u32 = 64;

fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(rgba).unwrap();
}

/// Stripes and a gradient: a texture a far floor would shimmer with.
fn tile(w: u32, h: u32) -> Vec<u8> {
    let mut px = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let s = if (x / 2 + y) % 2 == 0 { 230 } else { 30 };
            px.extend_from_slice(&[s, (y * 255 / h) as u8, 120, 255]);
        }
    }
    px
}

fn project(dir: &Path, extra: &str) -> PathBuf {
    let root = dir.join("assets");
    write_png(
        &root.join("shared/sprites/floor.png"),
        SIDE,
        SIDE,
        &tile(SIDE, SIDE),
    );
    write_png(
        &root.join("shared/sprites/hud.png"),
        SIDE,
        SIDE,
        &tile(SIDE, SIDE),
    );
    write_png(&root.join("shared/sprites/odd.png"), 48, 48, &tile(48, 48));
    std::fs::write(
        root.join("manifest.toml"),
        format!(
            "version = 1\n\
             [sprites.floor]\nfile = \"sprites/floor.png\"\nformats = {{ n64 = \"CI8\", pc = \"BC1\", web = \"KTX2-UASTC\" }}\nmipmaps = true\n\
             [sprites.hud]\nfile = \"sprites/hud.png\"\nformats = {{ n64 = \"CI8\", pc = \"BC1\", web = \"KTX2-UASTC\" }}\n{extra}"
        ),
    )
    .unwrap();
    root
}

#[test]
fn the_pc_bake_writes_the_chain_and_the_loader_splits_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path(), "");
    let out = dir.path().join("pc");
    bake_all(&root, Platform::Pc, &out).unwrap_or_else(|e| panic!("{e}"));
    let floor = asset_id("sprites/floor");
    let master = std::fs::read(out.join(format!("{floor:08x}.sprite"))).unwrap();
    assert_eq!(&master[..4], b"TSPM", "a mipmapped master says so");
    let hud = asset_id("sprites/hud");
    let plain = std::fs::read(out.join(format!("{hud:08x}.sprite"))).unwrap();
    assert_eq!(&plain[..4], b"TSPR", "the others are unchanged");

    let loaded = load_dir(&out, None).unwrap();
    let s = loaded.sprites.iter().find(|s| s.id == floor).unwrap();
    assert!(s.mipmaps);
    assert_eq!(s.rgba, tile(SIDE, SIDE), "level 0 is the master");
    let c = s.compressed.as_ref().unwrap();
    assert_eq!(c.format, BcFormat::Bc1);
    assert_eq!(c.data.len() as u64, BcFormat::Bc1.chain_bytes(SIDE, SIDE));
    let levels = s.compressed_levels().unwrap();
    assert_eq!(levels.len(), trino_core::mip::levels(SIDE, SIDE) as usize);
    assert_eq!(levels.len(), 5, "64 .. 4");
    // Level 0's blocks are what a plain sprite's file holds: the chain only
    // adds levels.
    let h = loaded.sprites.iter().find(|s| s.id == hud).unwrap();
    assert!(!h.mipmaps);
    assert_eq!(levels[0], &h.compressed.as_ref().unwrap().data[..]);
    assert_eq!(h.compressed_levels().unwrap().len(), 1);
    // A GPU without BC gets level 0 decoded, like any BC sprite.
    assert_eq!(s.pc_pixels()[..], h.pc_pixels()[..]);
    // Each level is the chain trino_core::mip makes, encoded.
    let mut chain = vec![0u8; trino_core::mip::rgba8_chain_bytes(SIDE, SIDE)];
    chain[..(SIDE * SIDE * 4) as usize].copy_from_slice(&tile(SIDE, SIDE));
    trino_core::mip::fill_rgba8_chain(&mut chain, SIDE, SIDE);
    let at = trino_core::mip::rgba8_level_offset(SIDE, SIDE, 2);
    let l2 = &chain[at..at + 16 * 16 * 4];
    assert_eq!(levels[2], &BcFormat::Bc1.encode(16, 16, l2)[..]);
    // A chain one level short is a damaged file.
    let bc = std::fs::read(out.join(format!("{floor:08x}.bc"))).unwrap();
    std::fs::write(out.join(format!("{floor:08x}.bc")), &bc[..bc.len() - 8]).unwrap();
    assert!(load_dir(&out, None).err().unwrap().contains("bad BCn blob"));
}

#[test]
fn the_web_bake_writes_ktx2_levels() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path(), "");
    let out = dir.path().join("web");
    let report = bake_all(&root, Platform::Web, &out).unwrap_or_else(|e| panic!("{e}"));
    let entry = |l: &str| report.entries.iter().find(|e| e.logical == l).unwrap();
    let file = |l: &str| std::fs::read(out.join(entry(l).ktx2.as_ref().unwrap())).unwrap();
    let floor = texture::ktx2::parse(&file("sprites/floor")).unwrap();
    assert_eq!(floor.levels, 5);
    let hud = texture::ktx2::parse(&file("sprites/hud")).unwrap();
    assert_eq!(hud.levels, 1);
    // Level 0 decodes to the same pixels with or without the chain.
    assert_eq!(
        texture::ktx2::decode(&file("sprites/floor")).unwrap(),
        texture::ktx2::decode(&file("sprites/hud")).unwrap()
    );
}

#[test]
fn the_consoles_bake_the_same_bytes_and_odd_sizes_fail() {
    for platform in [Platform::N64, Platform::N3ds] {
        let dir = tempfile::tempdir().unwrap();
        let root = project(dir.path(), "");
        let out = dir.path().join("out");
        let report = bake_all(&root, platform, &out).unwrap_or_else(|e| panic!("{e}"));
        let format = |l: &str| {
            report
                .entries
                .iter()
                .find(|e| e.logical == l)
                .unwrap()
                .format
                .clone()
        };
        assert_eq!(
            format("sprites/floor"),
            format("sprites/hud"),
            "{platform:?}"
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let root = project(
        dir.path(),
        "[sprites.odd]\nfile = \"sprites/odd.png\"\nformats = { n64 = \"CI8\" }\nmipmaps = true\n",
    );
    let err = bake_all(&root, Platform::Pc, &dir.path().join("pc"))
        .err()
        .unwrap()
        .to_string();
    assert!(
        err.contains("power-of-two") && err.contains("48x48"),
        "{err}"
    );
}

/// Opaque bricks and a darker, low mortar: the alpha is a height.
fn bricks() -> Vec<u8> {
    (0..SIDE * SIDE)
        .flat_map(|i| {
            let (x, y) = (i % SIDE, i / SIDE);
            let mortar = y % 16 < 3 || (x + y / 16 * 16) % 32 < 3;
            if mortar {
                [60, 55, 50, 32]
            } else {
                [190, 110, 80, 250]
            }
        })
        .collect()
}

/// `mip_alpha` (issue #239) through both bakes: the levels of the files are
/// the ones the renderer makes from the master with the loaded option, and
/// the default's are not them.
#[test]
fn the_baked_chain_is_the_runtime_one_whatever_the_alpha_means() {
    use trino_core::mip::{self, MipAlpha};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("assets");
    write_png(&root.join("shared/sprites/wall.png"), SIDE, SIDE, &bricks());
    let sprite = |name: &str, extra: &str| {
        format!(
            "[sprites.{name}]\nfile = \"sprites/wall.png\"\nmipmaps = true\n{extra}\
             formats = {{ n64 = \"RGBA5551\", pc = \"BC7\", web = \"KTX2-UASTC\" }}\n"
        )
    };
    let manifest = format!(
        "version = 1\n{}{}{}",
        sprite("plain", ""),
        sprite("opacity", "mip_alpha = \"opacity\"\n"),
        sprite("height", "mip_alpha = \"data\"\n"),
    );
    std::fs::write(root.join("manifest.toml"), manifest).unwrap();
    let chain_of = |alpha: MipAlpha| {
        let mut c = vec![0u8; mip::rgba8_chain_bytes(SIDE, SIDE)];
        c[..(SIDE * SIDE * 4) as usize].copy_from_slice(&bricks());
        assert!(mip::fill_rgba8_chain_with(&mut c, SIDE, SIDE, alpha));
        c
    };
    let level = |c: &[u8], l: u32| {
        let at = mip::rgba8_level_offset(SIDE, SIDE, l);
        let (w, h) = mip::level_size(SIDE, SIDE, l);
        (w, h, c[at..at + (w * h * 4) as usize].to_vec())
    };

    let pc = dir.path().join("pc");
    bake_all(&root, Platform::Pc, &pc).unwrap_or_else(|e| panic!("{e}"));
    let loaded = load_dir(&pc, None).unwrap().sprites;
    let find = |name: &str| loaded.iter().find(|s| s.logical == name).unwrap();
    for (name, alpha) in [
        ("sprites/plain", MipAlpha::Opacity),
        ("sprites/opacity", MipAlpha::Opacity),
        ("sprites/height", MipAlpha::Data),
    ] {
        let s = find(name);
        assert_eq!((s.mipmaps, s.mip_alpha), (true, alpha), "{name}");
        // What an upload without BC makes, from what the loader says.
        let runtime = chain_of(s.mip_alpha);
        for (l, blocks) in s.compressed_levels().unwrap().iter().enumerate() {
            let (w, h, px) = level(&runtime, l as u32);
            assert_eq!(*blocks, BcFormat::Bc7.encode(w, h, &px), "{name} {l}");
        }
    }
    let data = |name: &str| &find(name).compressed.as_ref().unwrap().data;
    assert_eq!(data("sprites/plain"), data("sprites/opacity"));
    assert_ne!(data("sprites/plain"), data("sprites/height"));

    let web = dir.path().join("web");
    bake_all(&root, Platform::Web, &web).unwrap_or_else(|e| panic!("{e}"));
    let file =
        |name: &str| std::fs::read(web.join(format!("{:08x}.ktx2", asset_id(name)))).unwrap();
    let (plain, height) = (file("sprites/plain"), file("sprites/height"));
    assert_eq!(plain, file("sprites/opacity"));
    // The file says how, for a browser that makes the chain again.
    assert_eq!(mip::ktx2_mip_alpha(&plain), MipAlpha::Opacity);
    assert_eq!(mip::ktx2_mip_alpha(&height), MipAlpha::Data);
    for (f, alpha) in [(&plain, MipAlpha::Opacity), (&height, MipAlpha::Data)] {
        assert_eq!(texture::ktx2::parse(f).unwrap().levels, 5);
        assert!(texture::ktx2::decode(f).is_ok(), "{alpha:?}");
        let at = |i: usize| u64::from_le_bytes(f[i..i + 8].try_into().unwrap()) as usize;
        let runtime = chain_of(alpha);
        for l in 0..5 {
            // A UASTC level is its blocks as they are: the same pixels
            // encoded alone.
            let (w, h, px) = level(&runtime, l);
            let alone = texture::ktx2::encode(texture::Ktx2Mode::Uastc, w, h, &px).unwrap();
            let own = |f: &[u8], e: usize| {
                let n = |i: usize| u64::from_le_bytes(f[i..i + 8].try_into().unwrap()) as usize;
                f[n(e)..n(e) + n(e + 8)].to_vec()
            };
            let e = 80 + 24 * l as usize;
            assert_eq!(at(e) % 16, 0, "aligned");
            assert_eq!(own(f, e), own(&alone.ktx2, 80), "{alpha:?} level {l}");
        }
    }
}
