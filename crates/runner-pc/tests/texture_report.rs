//! `texture report`'s bytes against what the renderer counts at run time
//! (`TRINO_TEXTURES`, issue #363): the same project baked, uploaded by the
//! runner and measured by the report, mip chains included.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use trino_asset_pipeline::texture::{self, ktx2};
use trino_asset_pipeline::{Manifest, Platform, bake_all};
use trino_core::{Color, Rect, Renderer};
use trino_platform_pc::{CompressedFormat, PcAudio, PcPlatform, PcRenderer, SimProfile};

fn write_png(path: &Path, w: u32, h: u32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let rgba: Vec<u8> = (0..w * h)
        .flat_map(|i| {
            let (x, y) = (i % w, i / w);
            [(x * 4) as u8, (y * 4) as u8, ((x ^ y) * 4) as u8, 255]
        })
        .collect();
    let mut enc = png::Encoder::new(std::fs::File::create(path).unwrap(), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&rgba).unwrap();
}

/// A bitmap font of the engine, a BC1, a BC3 and a BC7 chain, a non-square
/// RGBA8 chain, a sprite without one, and a palette of three surfaces with
/// dirt.
fn project(root: &Path) -> PathBuf {
    let assets = root.join("assets");
    for (name, w, h) in [
        ("bc1", 128, 128),
        ("bc3", 64, 32),
        ("bc7", 32, 32),
        ("rgba", 64, 16),
        ("plain", 20, 12),
    ] {
        write_png(&assets.join(format!("shared/sprites/{name}.png")), w, h);
    }
    let font = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/shared/fonts/trino5x7.png");
    std::fs::create_dir_all(assets.join("shared/fonts")).unwrap();
    std::fs::copy(font, assets.join("shared/fonts/small.png")).unwrap();
    let sprite = |name: &str, format: &str, mips: bool| {
        format!(
            "[sprites.{name}]\nfile = \"sprites/{name}.png\"\nmipmaps = {mips}\n\
             formats = {{ n64 = \"RGBA5551\", pc = \"{format}\" }}\n"
        )
    };
    let mut palette = String::new();
    for name in ["stone", "sand", "wood", "grime"] {
        let side = if name == "grime" { 16 } else { 32 };
        write_png(
            &assets.join(format!("shared/sprites/{name}.png")),
            side,
            side,
        );
        palette +=
            &format!("[sprites.{name}]\nfile = \"sprites/{name}.png\"\npalette_only = true\n");
    }
    std::fs::create_dir_all(assets.join("surfaces")).unwrap();
    std::fs::write(
        assets.join("surfaces/walls.palette.ron"),
        r#"(version: 1, entries: [
            (index: 0, name: "stone", color: "sprites/stone"),
            (index: 1, name: "sand", color: "sprites/sand"),
            (index: 2, name: "wood", color: "sprites/wood"),
        ], dirt: "sprites/grime")"#,
    )
    .unwrap();
    palette += "[palettes.walls]\nfile = \"surfaces/walls.palette.ron\"\n";
    std::fs::write(
        assets.join("manifest.toml"),
        format!(
            "version = 1\n{palette}{}{}{}{}{}\
             [fonts.small]\nfile = \"fonts/small.png\"\ncell = [6, 10]\n",
            sprite("bc1", "BC1", true),
            sprite("bc3", "BC3", true),
            sprite("bc7", "BC7", true),
            sprite("rgba", "RGBA8", true),
            sprite("plain", "RGBA8", false),
        ),
    )
    .unwrap();
    assets
}

/// `bytes=` of a `TRINO_TEXTURES:` line.
fn counted(renderer: &PcRenderer) -> u64 {
    let line = trino_runner_pc::texture_line(renderer);
    let field = line.split(" bytes=").nth(1).unwrap();
    field.split(' ').next().unwrap().parse().unwrap()
}

/// Says why nothing was compared, past the harness's capture; with
/// `TRINO_REQUIRE_GPU` on Linux (CI's job) that is a failure.
fn skip(why: &str, required: bool) {
    assert!(
        !(required && std::env::var_os("TRINO_REQUIRE_GPU").is_some()),
        "TRINO_REQUIRE_GPU set: {why}"
    );
    let _ = writeln!(
        std::io::stderr(),
        "SKIPPED texture_report: nothing was compared: {why}"
    );
}

#[test]
fn the_report_counts_what_trino_textures_counts() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let assets = project(dir.path());
    let out = dir.path().join("baked");
    bake_all(&assets, Platform::Pc, &out).unwrap_or_else(|e| panic!("{e}"));
    let mut renderer = match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(r) => r,
        Err(e) => return skip(&format!("no GPU ({e})"), true),
    };
    if !renderer.supports_bc() {
        return skip(
            "this GPU samples no BC, the runner uploads decoded pixels",
            cfg!(target_os = "linux"),
        );
    }
    // What the renderer holds of its own before the project's textures: a 2D
    // rectangle makes the white texel, which a palette draw shades over too.
    renderer.begin_frame(Color::BLACK);
    renderer.fill_rect(Rect::new(0.0, 0.0, 1.0, 1.0), Color::WHITE);
    renderer.end_frame();
    let before = counted(&renderer);
    let mut audio = PcAudio::new_offline(48_000);
    let mut platform = PcPlatform::new(&SimProfile::Native.caps());
    trino_runner_pc::upload_assets(&out, &mut renderer, &mut audio, &mut platform, None).unwrap();

    let entries = texture::report_project(&assets, &[Platform::Pc]).unwrap();
    assert_eq!(entries.len(), 7);
    for e in &entries {
        let r = e.platforms[0].1.as_ref().unwrap();
        // A palette is two arrays and its dirt: the total below counts them.
        if e.logical == "surfaces/walls" {
            continue;
        }
        let chained = !matches!(e.logical.as_str(), "sprites/plain" | "fonts/small");
        assert_eq!(r.levels > 1, chained, "{}: {r:?}", e.logical);
        let id = trino_core::SpriteId::from_path(&e.logical);
        assert_eq!(renderer.sprite_bytes(id), r.memory_bytes, "{}", e.logical);
    }
    assert_eq!(entries[6].logical, "surfaces/walls");
    // The total the command prints.
    assert_eq!(
        counted(&renderer) - before,
        texture::memory_total(&entries, Platform::Pc)
    );
}

/// The Web has no `TRINO_TEXTURES` to read natively (the browser transcodes
/// the KTX2 file), so: the levels of the file the bake writes, uploaded as
/// blocks of the format a GPU with BC gets through the call the Web makes,
/// count what the report says.
#[test]
fn the_web_report_counts_the_chain_the_renderer_holds() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let assets = project(dir.path());
    let mut renderer = match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(r) => r,
        Err(e) => return skip(&format!("no GPU ({e})"), true),
    };
    if !renderer.supports_bc() {
        return skip("this GPU samples no BC", cfg!(target_os = "linux"));
    }
    let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();
    let mut chained = 0;
    for e in texture::report_project(&assets, &[Platform::Web]).unwrap() {
        let r = e.platforms[0].1.as_ref().unwrap();
        // (A palette's arrays are held in `palette_bake`'s report test.)
        if r.levels == 1 || e.logical == "surfaces/walls" {
            continue;
        }
        let (_, master) = texture::master(&assets, &manifest, &e.logical, Platform::Web).unwrap();
        let mode = ktx2::Ktx2Mode::parse(&r.format).unwrap_or_else(|| panic!("{}", r.format));
        let file = ktx2::encode_mipmapped(
            mode,
            master.width,
            master.height,
            &master.rgba,
            Default::default(),
        )
        .unwrap()
        .ktx2;
        let info = ktx2::parse(&file).unwrap();
        // The formats `platform-web` transcodes to on a BC GPU.
        let format = match (info.mode, info.alpha) {
            (ktx2::Ktx2Mode::Uastc, _) => CompressedFormat::Bc7,
            (ktx2::Ktx2Mode::Etc1s, false) => CompressedFormat::Bc1,
            (ktx2::Ktx2Mode::Etc1s, true) => CompressedFormat::Bc3,
        };
        let blocks: Vec<Vec<u8>> = (0..info.levels)
            .map(|l| {
                let (w, h) = trino_core::mip::level_size(info.width, info.height, l);
                vec![0; (w / 4 * (h / 4) * format.block_bytes()) as usize]
            })
            .collect();
        let levels: Vec<&[u8]> = blocks.iter().map(Vec::as_slice).collect();
        let id = trino_core::SpriteId::from_path(&e.logical);
        assert!(renderer.upload_sprite_compressed_levels(
            id,
            info.width,
            info.height,
            format,
            &levels,
            None
        ));
        assert_eq!(renderer.sprite_bytes(id), r.memory_bytes, "{}", e.logical);
        chained += 1;
    }
    assert_eq!(chained, 4);
}
