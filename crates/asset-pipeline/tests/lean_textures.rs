//! What ships of a texture (issue #309): a browser gets its KTX2 file alone,
//! a PC package its BC blocks alone. Nothing of the picture may go with the
//! copy that stays out.

use std::path::Path;

use trino_asset_pipeline::texture::{bc, ktx2};
use trino_asset_pipeline::{
    BakeOptions, BundleLoad, LoadedAssets, LoadedSprite, Platform, bake_with_options, load_boot,
};
use trino_core::bundle::{Bundle, EntryKind};
use trino_core::mip::MipAlpha;
use trino_core::{HwTier, SpriteAlpha};

const SIDE: u32 = 32;

/// `alpha` over a smooth color field.
fn picture(alpha: impl Fn(u32, u32) -> u8) -> Vec<u8> {
    let texel = |i: u32| {
        let (x, y) = (i % SIDE, i / SIDE);
        let a = alpha(x, y);
        [(x * 8) as u8, (y * 4 + 60) as u8, (200 - x * 3) as u8, a]
    };
    (0..SIDE * SIDE).flat_map(texel).collect()
}

fn write_png(path: &Path, side: u32, rgba: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut enc = png::Encoder::new(std::fs::File::create(path).unwrap(), side, side);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(rgba).unwrap();
}

/// Two groups: textures one after another, of every alpha class, with and
/// without a chain, one no block format can hold, and a blob at the end.
fn project(dir: &Path) -> std::path::PathBuf {
    let root = dir.join("assets");
    let png = |name: &str, px: &[u8]| {
        write_png(&root.join(format!("shared/sprites/{name}.png")), SIDE, px);
    };
    png("solid", &picture(|_, _| 255));
    png("fence", &picture(|x, _| if x % 8 < 4 { 0 } else { 255 }));
    png("smoke", &picture(|_, y| (y * 8 + 7) as u8));
    let odd: Vec<u8> = (0..10 * 10 * 4u32).map(|i| (i * 7) as u8 | 1).collect();
    write_png(&root.join("shared/sprites/odd.png"), 10, &odd);
    std::fs::write(root.join("shared/note.bin"), b"the last one").unwrap();
    let sprite = |name: &str, file: &str, pc: &str, web: &str, more: &str| {
        format!(
            "[sprites.{name}]\nfile = \"sprites/{file}.png\"\n{more}\
             formats = {{ n64 = \"RGBA5551\", pc = \"{pc}\", web = \"{web}\" }}\n"
        )
    };
    let level = "groups = [\"level\"]\n";
    let chain = "groups = [\"level\", \"other\"]\nmipmaps = true\n";
    let data = "groups = [\"level\"]\nmipmaps = true\nmip_alpha = \"data\"\n";
    let manifest = [
        "version = 1\n[groups.level]\n[groups.other]\n".to_string(),
        sprite("boot", "solid", "BC1", "KTX2-ETC1S", ""),
        sprite("a_solid", "solid", "BC1", "KTX2-ETC1S", level),
        sprite("b_fence", "fence", "BC7", "KTX2-UASTC", chain),
        sprite("c_height", "smoke", "BC7", "KTX2-UASTC", data),
        sprite("d_smoke", "smoke", "BC3", "KTX2-ETC1S", level),
        sprite("e_odd", "odd", "RGBA8", "RGBA8", level),
        "[blobs.note]\nfile = \"note.bin\"\ngroups = [\"level\"]\n".to_string(),
    ];
    std::fs::write(root.join("manifest.toml"), manifest.concat()).unwrap();
    root
}

fn bake(root: &Path, platform: Platform, out: &Path, opts: BakeOptions) {
    bake_with_options(root, platform, out, opts).unwrap_or_else(|e| panic!("{e}"));
}

fn group(out: &Path, name: &str) -> Vec<u8> {
    let g = trino_core::GroupId::from_name(name);
    let files = std::fs::read_dir(out.join("groups")).unwrap().flatten();
    let bundles = files.map(|f| std::fs::read(f.path()).unwrap());
    let mut of_group = bundles.filter(|b| Bundle::parse(b).unwrap().group() == g.0);
    of_group
        .next()
        .unwrap_or_else(|| panic!("no bundle {name}"))
}

/// The bundle as a host loads it, `workers` assets at a time.
fn load(bundle: Vec<u8>, workers: u32) -> LoadedAssets {
    let mut out = LoadedAssets::default();
    let mut l = BundleLoad::from_bytes(bundle, "test".into(), HwTier::Base).unwrap();
    while !l.is_done() {
        l.step_many(workers, &mut out).unwrap();
    }
    let (done, total) = l.progress();
    assert_eq!(done, total);
    out.sprites.sort_by_key(|s| s.id);
    out
}

/// Every id of `kind` in the bundle.
fn ids(bundle: &[u8], kinds: &[EntryKind]) -> Vec<u32> {
    let b = Bundle::parse(bundle).unwrap();
    let of_kind = b.entries().filter(|e| kinds.contains(&e.kind));
    of_kind.map(|e| e.id).collect()
}

fn id(name: &str) -> u32 {
    trino_core::asset_id(&format!("sprites/{name}"))
}

const TEXTURES: [EntryKind; 4] = [
    EntryKind::Sprite,
    EntryKind::SpriteKtx2,
    EntryKind::SpriteBc,
    EntryKind::SpritePreview3ds,
];

#[test]
fn a_web_bundle_has_one_entry_per_texture_and_all_of_them_load() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let out = dir.path().join("web");
    bake(&root, Platform::Web, &out, BakeOptions::dev(2));
    let level = group(&out, "level");

    let names = ["a_solid", "b_fence", "c_height", "d_smoke", "e_odd"];
    let mut want: Vec<u32> = names.map(id).to_vec();
    let mut got = ids(&level, &TEXTURES);
    want.sort_unstable();
    got.sort_unstable();
    assert_eq!(got, want, "one entry per texture");
    // The one no browser format holds is still there, as pixels.
    assert_eq!(ids(&level, &[EntryKind::Sprite]), [id("e_odd")]);

    for workers in [1, 4] {
        let assets = load(level.clone(), workers);
        let mut loaded: Vec<u32> = assets.sprites.iter().map(|s| s.id).collect();
        loaded.sort_unstable();
        assert_eq!(loaded, want, "{workers} workers: a texture was lost");
        assert_eq!(assets.blobs.len(), 1);
        for s in &assets.sprites {
            // Its pixels are the KTX2 file's, the file the loose one.
            let Some(file) = &s.ktx2 else {
                assert_eq!(s.id, id("e_odd"));
                continue;
            };
            let loose = std::fs::read(out.join(format!("{:08x}.ktx2", s.id))).unwrap();
            assert!(*file == loose, "{:08x}", s.id);
            assert!(s.rgba == ktx2::decode(&loose).unwrap(), "{:08x}", s.id);
            let chain = s.id == id("b_fence") || s.id == id("c_height");
            assert_eq!(s.mipmaps, chain);
            assert_eq!(s.mip_alpha == MipAlpha::Data, s.id == id("c_height"));
        }
    }
    // A texture of two groups is whole in both.
    let other = load(group(&out, "other"), 2);
    assert_eq!(other.sprites.len(), 1);
    assert!(other.sprites[0].ktx2.is_some());
}

#[test]
fn a_native_package_holds_the_blocks_alone_and_loses_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let (dev, lean) = (dir.path().join("dev"), dir.path().join("lean"));
    bake(&root, Platform::Pc, &dev, BakeOptions::dev(2));
    let opts = BakeOptions::for_pc_package("native", 2);
    bake(&root, Platform::Pc, &lean, opts);

    // Boot's texture, loose: blocks, no master.
    let loose = |out: &Path, ext: &str| out.join(format!("{:08x}.{ext}", id("boot"))).is_file();
    assert!(loose(&dev, "sprite") && loose(&dev, "bc"));
    assert!(!loose(&lean, "sprite") && loose(&lean, "bc"));
    let level = group(&lean, "level");
    assert_eq!(ids(&level, &TEXTURES).len(), 5);
    assert!(ids(&level, &[EntryKind::SpriteBc]).is_empty());

    let mut full = load(group(&dev, "level"), 1).sprites;
    full.extend(boot(&dev));
    let mut few = load(level, 3).sprites;
    few.extend(boot(&lean));
    assert_eq!(full.len(), 6);
    assert_eq!(few.len(), 6);
    for (a, b) in full.iter().zip(&few) {
        let name = &a.logical;
        assert_eq!((a.id, a.width, a.height), (b.id, b.width, b.height));
        assert_eq!((a.mipmaps, a.mip_alpha), (b.mipmaps, b.mip_alpha), "{name}");
        assert_eq!(a.alpha, b.alpha, "{name}");
        assert_eq!(a.alpha, SpriteAlpha::of_rgba(&a.rgba), "{name}");
        let blocks = |s: &LoadedSprite| s.compressed.as_ref().map(|c| (c.format, c.data.clone()));
        assert!(blocks(a) == blocks(b), "{name}: other blocks");
        assert!(a.pc_pixels() == b.pc_pixels(), "{name}: other pixels");
        // The raw pixels stay only where there are no blocks.
        assert_eq!(b.rgba.is_empty(), b.compressed.is_some(), "{name}");
    }
    let class = |name: &str| few.iter().find(|s| s.id == id(name)).unwrap().alpha;
    assert_eq!(class("a_solid"), SpriteAlpha::Opaque);
    assert_eq!(class("b_fence"), SpriteAlpha::Cutout);
    assert_eq!(class("d_smoke"), SpriteAlpha::Blend);

    // The N64 look draws the blocks too, the 3DS look the master.
    let of = |profile: &str| {
        let out = dir.path().join(profile);
        let opts = BakeOptions::for_pc_package(profile, 2);
        bake(&root, Platform::Pc, &out, opts);
        let sprites = load(group(&out, "level"), 1).sprites;
        (loose(&out, "sprite"), loose(&out, "bc"), sprites)
    };
    let (master, blocks, _) = of("n64");
    assert!(!master && blocks);
    let (master, blocks, sprites) = of("3ds");
    assert!(master && !blocks);
    for s in &sprites {
        assert!(!s.rgba.is_empty() && s.compressed.is_none(), "{:08x}", s.id);
    }
}

fn boot(out: &Path) -> Vec<LoadedSprite> {
    let mut boot = load_boot(out, None).unwrap().sprites;
    boot.retain(|s| s.id == id("boot"));
    boot
}

/// A font is a table and an atlas under one id: the atlas ships in one form,
/// and neither hides the other from the loader.
#[test]
fn a_font_keeps_its_table_and_one_atlas() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("assets");
    std::fs::create_dir_all(root.join("shared/fonts")).unwrap();
    let ttf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../editor/assets/fonts/JetBrainsMono-Regular.ttf");
    std::fs::copy(ttf, root.join("shared/fonts/mono.ttf")).unwrap();
    let font = |name: &str, size: u32| {
        format!(
            "[fonts.{name}]\nfile = \"fonts/mono.ttf\"\nsize = {size}.0\nantialias = true\n\
             groups = [\"level\"]\nformats = {{ pc = \"BC3\", web = \"KTX2-UASTC\" }}\n"
        )
    };
    let manifest = [
        "version = 1\n[groups.level]\n",
        &font("a", 12),
        &font("b", 20),
    ]
    .concat();
    std::fs::write(root.join("manifest.toml"), manifest).unwrap();
    let fonts = ["a", "b"].map(|n| trino_core::asset_id(&format!("fonts/{n}")));

    let dev = dir.path().join("dev");
    bake(&root, Platform::Pc, &dev, BakeOptions::dev(2));
    let full = load(group(&dev, "level"), 1);
    let of = |all: &LoadedAssets, id: u32| {
        let table = all
            .fonts
            .iter()
            .find(|f| f.id == id)
            .map(|f| f.table.clone());
        let atlas = all.sprites.iter().position(|s| s.id == id);
        (table.expect("no table"), atlas.expect("no atlas"))
    };
    for (platform, opts, kind) in [
        (Platform::Web, BakeOptions::dev(2), EntryKind::SpriteKtx2),
        // The blocks alone are a `Sprite` entry.
        (
            Platform::Pc,
            BakeOptions::for_pc_package("native", 2),
            EntryKind::Sprite,
        ),
    ] {
        let out = dir.path().join(platform.key());
        bake(&root, platform, &out, opts);
        let bundle = group(&out, "level");
        let mut want = fonts.to_vec();
        want.sort_unstable();
        for kinds in [&TEXTURES[..], &[kind], &[EntryKind::Font]] {
            let mut got = ids(&bundle, kinds);
            got.sort_unstable();
            assert_eq!(got, want, "{platform:?}: {kinds:?}");
        }
        for workers in [1, 3] {
            let lean = load(bundle.clone(), workers);
            assert_eq!((lean.fonts.len(), lean.sprites.len()), (2, 2));
            for id in fonts {
                let ((ta, a), (tb, b)) = (of(&full, id), of(&lean, id));
                assert!(ta == tb, "{platform:?}: another table");
                let (a, b) = (&full.sprites[a], &lean.sprites[b]);
                assert_eq!((a.width, a.height), (b.width, b.height));
                assert_eq!(a.alpha, b.alpha, "{platform:?}");
                match platform {
                    Platform::Web => assert!(b.ktx2.is_some()),
                    _ => {
                        assert!(b.rgba.is_empty() && b.compressed.is_some());
                        assert!(a.pc_pixels() == b.pc_pixels());
                    }
                }
            }
        }
    }
}

/// A package's file is what a player has: a damaged one is refused.
#[test]
fn a_damaged_block_sprite_is_refused() {
    let rgba = picture(|_, _| 255);
    let format = trino_asset_pipeline::BcFormat::Bc1;
    let traits = bc::Traits {
        chain: Some(MipAlpha::Opacity),
        alpha: SpriteAlpha::Opaque,
    };
    let blocks = format.encode_chain(SIDE, SIDE, &rgba, MipAlpha::Opacity);
    let good = bc::BlockSprite {
        width: SIDE,
        height: SIDE,
        format,
        traits,
        blocks: &blocks,
    }
    .write();
    let read = |file: &[u8]| trino_asset_pipeline::parse_baked("sprite", file.to_vec());
    let s = &read(&good).unwrap().sprites[0];
    assert!(s.mipmaps && s.rgba.is_empty());
    assert_eq!(s.alpha, SpriteAlpha::Opaque);
    for cut in [0, 3, 19, 20, good.len() - 1] {
        assert!(read(&good[..cut]).is_err(), "{cut} bytes");
    }
    // Width, height, format, chain, alpha class; and a chain's blocks that
    // say they are one level.
    for (at, value) in [(4, 31), (4, 0), (8, 64), (12, 9), (16, 3), (17, 3), (16, 0)] {
        let mut bad = good.clone();
        bad[at] = value;
        assert!(read(&bad).is_err(), "byte {at} = {value}");
    }
}
