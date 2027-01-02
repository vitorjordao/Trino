//! Relief edges (issue #368, ADR 0124): the manifest's `relief_edges`,
//! through the public API.

use std::collections::BTreeMap;
use std::path::Path;

use trino_asset_pipeline::scene_check::{Checker, scene_files};
use trino_asset_pipeline::{
    BakeMode, BundleLoad, LoadedAssets, Manifest, Platform, bake_all, bake_for_run, bake_recorded,
    load_dir,
};
use trino_core::render3d::Mesh;

/// A block of 1 x 1 x 1 with its feet at the origin.
const BLOCK: &str = "(shape: Box(size: (1.0, 1.0, 1.0)), color: (180, 170, 160, 255), \
                     pivot: Bottom)";

const LINE: &str = "relief_edges = { material = \"materials/stone\", width = 0.2, divisions = 4 }";

/// Stones: dark joints every 16 texels.
fn height_png(path: &Path) {
    let (w, h) = (64u32, 64u32);
    let pixels: Vec<u8> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            if x % 16 < 2 || y % 16 < 2 { 0 } else { 220 }
        })
        .collect();
    let file = std::fs::File::create(path).unwrap();
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&pixels).unwrap();
}

/// A project with a block, a stone material and `more` in the block's table.
fn project(more: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("assets");
    for d in ["shared/models", "shared/sprites", "materials"] {
        std::fs::create_dir_all(assets.join(d)).unwrap();
    }
    std::fs::write(assets.join("shared/models/block.prim.ron"), BLOCK).unwrap();
    height_png(&assets.join("shared/sprites/stone_h.png"));
    material(
        dir.path(),
        "maps: (height: \"sprites/stone_h\", relief_mm: 40)",
    );
    let text = format!(
        "version = 1\n[sprites.stone_h]\nfile = \"sprites/stone_h.png\"\nkind = \"height\"\n\
         [models.block]\nfile = \"models/block.prim.ron\"\n{more}\n"
    );
    std::fs::write(assets.join("manifest.toml"), text).unwrap();
    dir
}

fn material(project: &Path, body: &str) {
    let text = format!("(version: 1, {body})");
    let path = project.join("assets/materials/stone.material.ron");
    std::fs::write(path, text).unwrap();
}

/// The baked bytes of each model.
fn models(project: &Path, platform: Platform) -> BTreeMap<String, Vec<u8>> {
    let out = tempfile::tempdir().unwrap();
    let report = bake_all(&project.join("assets"), platform, out.path()).unwrap();
    report
        .entries
        .iter()
        .filter(|e| e.kind == "model")
        .map(|e| {
            let bytes = std::fs::read(out.path().join(&e.file)).unwrap();
            (e.logical.clone(), bytes)
        })
        .collect()
}

fn tris(bytes: &[u8]) -> usize {
    Mesh::from_tmdl(bytes).unwrap().index_count / 3
}

fn positions(bytes: &[u8]) -> Vec<[f32; 3]> {
    let mesh = Mesh::from_tmdl(bytes).unwrap();
    (0..mesh.vertex_count)
        .map(|i| {
            let p = mesh.position(i);
            [p.x, p.y, p.z]
        })
        .collect()
}

#[test]
fn the_strip_breaks_the_blocks_edges_without_opening_it() {
    let plain = &models(project("").path(), Platform::Pc)["models/block"];
    let cut = &models(project(LINE).path(), Platform::Pc)["models/block"];
    assert!(
        tris(cut) > tris(plain) * 10,
        "{} {}",
        tris(cut),
        tris(plain)
    );

    // Inward only: nothing leaves the block, and its corners are gone.
    let at = positions(cut);
    for p in &at {
        assert!(p[0].abs() <= 0.5 && p[2].abs() <= 0.5, "{p:?}");
        assert!((0.0..=1.0).contains(&p[1]), "{p:?}");
    }
    let corners = at
        .iter()
        .filter(|p| p[0].abs() == 0.5 && p[2].abs() == 0.5 && (p[1] == 0.0 || p[1] == 1.0))
        .count();
    assert_eq!(corners, 0, "a corner stayed");
    // The middle of a face did not move.
    assert!(
        at.iter()
            .any(|p| p[1] == 1.0 && p[0].abs() < 0.2 && p[2].abs() < 0.2),
        "the top's middle left its face"
    );

    // Watertight: every edge between two welded positions has two triangles.
    let mesh = Mesh::from_tmdl(cut).unwrap();
    let mut points: Vec<[u32; 3]> = Vec::new();
    let mut point = |i: usize| {
        let key = at[i].map(|c| (c + 0.0).to_bits());
        match points.iter().position(|p| *p == key) {
            Some(n) => n,
            None => {
                points.push(key);
                points.len() - 1
            }
        }
    };
    let mut edges: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for t in 0..mesh.index_count / 3 {
        let p = [0, 1, 2].map(|k| point(mesh.index(t * 3 + k) as usize));
        for k in 0..3 {
            let (a, b) = (p[k], p[(k + 1) % 3]);
            *edges.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    let open: Vec<_> = edges.iter().filter(|(_, n)| **n != 2).collect();
    assert!(
        open.is_empty(),
        "{} edges are not shared by two",
        open.len()
    );
}

#[test]
fn two_bakes_give_the_same_bytes() {
    // (Named on the 3DS, so a console's strip, normals turned, is baked too.)
    let named = "relief_edges = { material = \"materials/stone\", width = 0.2, \
                 divisions = { pc = 4, n64 = 2, 3ds = 2 } }";
    let dir = project(named);
    for platform in [Platform::Pc, Platform::N64, Platform::N3ds] {
        assert_eq!(
            models(dir.path(), platform),
            models(dir.path(), platform),
            "{platform:?}"
        );
    }
}

#[test]
fn without_the_key_and_where_there_is_no_strip_the_bytes_are_the_same() {
    let plain = project("");
    // A console has none unless it is named, and `divisions = 0` is none at all.
    let asked = project(LINE);
    let off = project("relief_edges = { material = \"materials/stone\", divisions = 0 }");
    for platform in [Platform::Pc, Platform::Web, Platform::N64, Platform::N3ds] {
        let want = models(plain.path(), platform);
        assert_eq!(models(off.path(), platform), want, "{platform:?}");
        let got = models(asked.path(), platform);
        let console = matches!(platform, Platform::N64 | Platform::N3ds);
        assert_eq!(got == want, console, "{platform:?}");
    }
    let named = project(
        "relief_edges = { material = \"materials/stone\", divisions = { pc = 4, n64 = 2 } }",
    );
    let n64 = models(named.path(), Platform::N64);
    assert_ne!(n64, models(plain.path(), Platform::N64));
    let (low, high) = (
        &n64["models/block"],
        &models(named.path(), Platform::Pc)["models/block"],
    );
    assert!(tris(low) < tris(high));
}

#[test]
fn levels_of_detail_are_cut_without_the_strip() {
    let lods = "lods = { error = [0.01] }";
    let plain = models(project(lods).path(), Platform::Pc);
    let cut = models(project(&format!("{LINE}\n{lods}")).path(), Platform::Pc);
    assert!(tris(&cut["models/block"]) > tris(&plain["models/block"]));
    // Level 1 is the block's own, byte for byte.
    assert_eq!(cut["models/block.lod1"], plain["models/block.lod1"]);
}

#[test]
fn a_change_of_the_height_or_the_material_rebakes_the_model() {
    let dir = project(LINE);
    let (assets, out) = (dir.path().join("assets"), dir.path().join("out"));
    let bake = || bake_recorded(&assets, Platform::Pc, &out, 2, BakeMode::Changed).unwrap();
    let changed = || {
        bake()
            .entries
            .iter()
            .any(|e| e.logical == "models/block" && e.changed)
    };
    assert!(changed());
    assert!(!changed());
    material(
        dir.path(),
        "maps: (height: \"sprites/stone_h\", relief_mm: 60)",
    );
    assert!(changed(), "the material's span");
    std::fs::write(assets.join("shared/sprites/stone_h.png"), b"not a picture").unwrap();
    let e = bake_recorded(&assets, Platform::Pc, &out, 2, BakeMode::Changed);
    assert!(
        e.is_err(),
        "an unreadable height must not keep the old strip"
    );
    height_png(&assets.join("shared/sprites/stone_h.png"));
    assert!(!changed(), "the same picture back bakes the same model");
}

#[test]
fn what_is_wrong_says_what_to_do() {
    // Out of range: the manifest does not load.
    for (line, want) in [
        ("width = 0", "relief_edges.width is 0"),
        ("width = 9", "relief_edges.width is 9"),
        ("angle = 0.5", "relief_edges.angle"),
        ("divisions = 40", "at most 16"),
        ("divisions = { pcc = 4 }", "names `pcc`"),
        ("depth = 3", "depth"),
    ] {
        let dir = project(&format!(
            "relief_edges = {{ material = \"materials/stone\", {line} }}"
        ));
        let e = Manifest::load(&dir.path().join("assets/manifest.toml")).unwrap_err();
        assert!(e.contains(want), "{line}: {e}");
    }
    let dir = project("relief_edges = { material = \"stone\" }");
    let e = Manifest::load(&dir.path().join("assets/manifest.toml")).unwrap_err();
    assert!(e.contains("name a material file"), "{e}");

    // What the material says: the model does not bake, and says why.
    let fails = |dir: &Path, want: &str| {
        let out = tempfile::tempdir().unwrap();
        let e = bake_all(&dir.join("assets"), Platform::Pc, out.path()).unwrap_err();
        let e = e.to_string();
        assert!(e.contains(want), "{e}");
    };
    let dir = project("relief_edges = { material = \"materials/gone\" }");
    fails(dir.path(), "there is no");
    for (body, want) in [
        ("shading: Gouraud", "has no maps.height"),
        ("maps: (height: \"sprites/stone_h\")", "has no relief_mm"),
        (
            "maps: (height: \"sprites/none\", relief_mm: 40)",
            "not in the manifest",
        ),
    ] {
        let dir = project(LINE);
        material(dir.path(), body);
        fails(dir.path(), want);
    }
}

/// A stone wall's usual material: a normal map, and the relief's depth.
#[test]
fn a_normal_map_beside_the_depth_still_bakes_a_scene() {
    let dir = project(LINE);
    let root = dir.path();
    height_png(&root.join("assets/shared/sprites/stone_n.png"));
    material(
        root,
        "maps: (normal: \"sprites/stone_n\", height: \"sprites/stone_h\", relief_mm: 40)",
    );
    let scene = "(version: 11, name: \"yard\", entities: [(name: \"block\", \
                 model: Some((path: \"models/block\", material: Some(\"materials/stone\"))))])";
    std::fs::create_dir_all(root.join("scenes")).unwrap();
    std::fs::write(root.join("scenes/yard.scene.ron"), scene).unwrap();
    let manifest = root.join("assets/manifest.toml");
    let text = std::fs::read_to_string(&manifest).unwrap()
        + "[sprites.stone_n]\nfile = \"sprites/stone_n.png\"\nkind = \"normal\"\n\
           [scenes.yard]\nfile = \"scenes/yard.scene.ron\"\n";
    std::fs::write(&manifest, &text).unwrap();

    let said = |root: &Path| {
        let lib = trino_scene::Library::load(root);
        assert!(lib.errors.is_empty(), "{:?}", lib.errors);
        let mut check = Checker::new(root, &lib);
        for file in scene_files(root) {
            check.scene_file(&file);
        }
        let all = check.report.problems.iter().map(|p| p.message.clone());
        all.filter(|m| m.contains("relief_mm")).collect::<Vec<_>>()
    };
    assert_eq!(said(root), Vec::<String>::new());
    for platform in [Platform::Pc, Platform::N64, Platform::N3ds] {
        let out = tempfile::tempdir().unwrap();
        bake_all(&root.join("assets"), platform, out.path()).unwrap();
    }
    // Without the strip nothing reads that depth, and `scene check` says so.
    std::fs::write(&manifest, text.replace(LINE, "")).unwrap();
    let said = said(root);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].contains("does nothing with maps.normal"),
        "{said:?}"
    );
}

/// What `groups/level.tbnd` of `out` holds.
fn level(out: &Path) -> LoadedAssets {
    let path = out.join("groups/level.tbnd");
    let mut load = BundleLoad::open(&path, trino_core::HwTier::Base).unwrap();
    let mut all = LoadedAssets::default();
    while !load.is_done() {
        load.step(&mut all).unwrap();
    }
    all
}

/// The PC's console profiles draw the console's strip, not the PC's: the
/// twins of a development run, loose and from a group's bundle.
#[test]
fn a_console_profile_draws_the_consoles_strip() {
    let line = "relief_edges = { material = \"materials/stone\", divisions = { pc = 4, 3ds = 2 } }";
    for group in ["", "groups = [\"level\"]"] {
        let dir = project(line);
        let root = dir.path();
        let manifest = root.join("assets/manifest.toml");
        let text = std::fs::read_to_string(&manifest).unwrap();
        let mut text = text.replace(line, &format!("{line}\n{group}"));
        if !group.is_empty() {
            text += "[groups.level]\n";
        }
        std::fs::write(&manifest, text).unwrap();
        let assets = root.join("assets");
        let loaded = |platform| {
            let out = tempfile::tempdir().unwrap();
            bake_for_run(&assets, platform, out.path()).unwrap();
            let mut all = load_dir(out.path(), None).unwrap();
            if !group.is_empty() {
                all = level(out.path());
            }
            all.models.remove(0)
        };
        let count = |blob: &[u8]| {
            let mesh = trino_core::render3d::Mesh::from_tmdl(blob).unwrap();
            mesh.index_count / 3
        };
        let pc = loaded(Platform::Pc);
        let n64 = count(pc.graded.as_ref().expect("the N64's twin"));
        let n3ds = count(pc.graded_3ds.as_ref().expect("the 3DS's twin"));
        assert!(n64 < n3ds && n3ds < count(&pc.tmdl), "{n64} {n3ds}");
        for (platform, twin) in [(Platform::N64, n64), (Platform::N3ds, n3ds)] {
            let out = tempfile::tempdir().unwrap();
            bake_all(&assets, platform, out.path()).unwrap();
            let all = if group.is_empty() {
                load_dir(out.path(), None).unwrap()
            } else {
                level(out.path())
            };
            assert_eq!(count(&all.models[0].tmdl), twin, "{platform:?}");
        }
    }
}

#[test]
fn the_3ds_twin_outlives_a_bake_that_reuses_its_model() {
    let line = "relief_edges = { material = \"materials/stone\", divisions = { pc = 4, 3ds = 2 } }";
    for group in ["", "groups = [\"level\"]\n"] {
        let dir = project(line);
        let assets = dir.path().join("assets");
        let manifest = assets.join("manifest.toml");
        let mut text = std::fs::read_to_string(&manifest).unwrap();
        // A sprite beside the model, and in its group.
        text += &format!("{group}[sprites.other]\nfile = \"sprites/other.png\"\n{group}");
        if !group.is_empty() {
            text += "[groups.level]\n";
        }
        std::fs::write(&manifest, text).unwrap();
        let other = assets.join("shared/sprites/other.png");
        height_png(&other);
        let out = tempfile::tempdir().unwrap();
        let bake = || bake_recorded(&assets, Platform::Pc, out.path(), 2, BakeMode::Changed);
        bake().unwrap();
        // Another asset changes: the model's bake is taken from the record.
        png_of(&other, 90);
        let report = bake().unwrap();
        let model = report
            .entries
            .iter()
            .find(|e| e.logical == "models/block")
            .unwrap();
        assert!(!model.changed, "the model baked again");
        let all = if group.is_empty() {
            load_dir(out.path(), None).unwrap()
        } else {
            level(out.path())
        };
        assert!(all.models[0].graded_3ds.is_some(), "{group:?}");
    }
}

/// A 4 x 4 picture of one grey.
fn png_of(path: &Path, grey: u8) {
    let file = std::fs::File::create(path).unwrap();
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), 4, 4);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&[grey; 16]).unwrap();
}

#[test]
fn a_levels_error_includes_how_far_the_strip_moved() {
    let lods = "lods = { error = [0.01] }";
    let error = |more: &str| {
        let dir = project(more);
        let out = tempfile::tempdir().unwrap();
        bake_all(&dir.path().join("assets"), Platform::Pc, out.path()).unwrap();
        let levels = trino_asset_pipeline::generated_lods(out.path()).unwrap();
        levels[0].2
    };
    let (plain, cut) = (error(lods), error(&format!("{LINE}\n{lods}")));
    // The stones' joints are 40 mm deep, and a corner of three faces moves
    // further than one of them.
    assert!(cut > plain + 0.03, "{plain} {cut}");
}

/// The same bytes on every system, which CI shows: Linux, Windows and macOS
/// run this. A change of the strip's code moves the number on purpose.
#[test]
fn a_strip_bakes_the_pinned_bytes() {
    let blob = &models(project(LINE).path(), Platform::Pc)["models/block"];
    let hash = |bytes: &[u8]| {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
    };
    // Without the march's weights, the bytes of the strip before it had them.
    let at = blob.windows(4).rposition(|w| w == b"RLFW").unwrap();
    let len = u32::from_le_bytes(blob[at + 4..at + 8].try_into().unwrap()) as usize;
    let rest = [&blob[..at], &blob[at + 8 + len..]].concat();
    assert_eq!(hash(&rest), 0x1880_3562_2491_18e5, "{:#018x}", hash(&rest));
    let all = hash(blob);
    assert_eq!(all, 0x34ea_fa15_cce5_da58, "{all:#018x}");
}

#[test]
fn levels_of_detail_get_no_console_twin() {
    let dir = project(
        "relief_edges = { material = \"materials/stone\", divisions = { pc = 4, n64 = 2 } }\n\
         lods = { error = [0.01] }",
    );
    let out = tempfile::tempdir().unwrap();
    bake_all(&dir.path().join("assets"), Platform::Pc, out.path()).unwrap();
    let all = load_dir(out.path(), None).unwrap();
    let model = |logical: &str| all.models.iter().find(|m| m.logical == logical).unwrap();
    assert!(model("models/block").graded.is_some(), "the model's twin");
    let levels = trino_asset_pipeline::generated_lods(out.path()).unwrap();
    assert!(!levels.is_empty());
    for (logical, _, _) in &levels {
        let level = model(logical);
        assert!(
            level.graded.is_none() && level.graded_3ds.is_none(),
            "{logical}"
        );
    }
}

/// What of a parallax's depth the march draws is none where the strip moved
/// the vertex by the height, all of it past the strip, and nothing of it is
/// written where nothing marches (ADR 0124).
#[test]
fn the_march_is_left_what_the_strip_did_not_move() {
    let dir = project(LINE);
    let baked = models(dir.path(), Platform::Pc);
    let mesh = Mesh::from_tmdl(&baked["models/block"]).unwrap();
    assert!(mesh.has_march_weights());
    let (mut strip, mut whole, mut between) = (0, 0, 0);
    for i in 0..mesh.vertex_count {
        let (p, w) = (mesh.position(i), mesh.march_weight(i));
        match w {
            0 => strip += 1,
            255 => whole += 1,
            _ => between += 1,
        }
        // How far under the nearest face of the block the vertex is: only
        // one the strip moved is under all of them.
        let under = [p.x.abs() - 0.5, (p.y - 0.5).abs() - 0.5, p.z.abs() - 0.5]
            .map(|d| d.abs())
            .into_iter()
            .fold(f32::INFINITY, f32::min);
        if under > 1e-3 {
            assert!(
                w < 255,
                "vertex {i} sank {under} m and marches it all again"
            );
        }
    }
    assert!(
        strip > 50 && whole > 8 && between > 50,
        "{strip} {whole} {between}"
    );

    // Nothing marches on a console, and a model without a strip has none.
    let named = project(
        "relief_edges = { material = \"materials/stone\", width = 0.2, \
         divisions = { pc = 4, n64 = 2, 3ds = 2 } }",
    );
    for platform in [Platform::N64, Platform::N3ds] {
        let baked = models(named.path(), platform);
        let mesh = Mesh::from_tmdl(&baked["models/block"]).unwrap();
        assert!(mesh.index_count / 3 > 12, "a strip on {}", platform.key());
        assert!(!mesh.has_march_weights(), "{}", platform.key());
    }
    let flat = project("");
    let baked = models(flat.path(), Platform::Pc);
    assert!(
        !Mesh::from_tmdl(&baked["models/block"])
            .unwrap()
            .has_march_weights()
    );
}

/// Where the model is too thin for the height's whole depth the strip stops
/// short, and the march keeps what it did not move: half of it here.
#[test]
fn a_capped_strip_leaves_the_march_the_rest() {
    let dir = project(LINE);
    // A wall 0.1 m thick under 80 mm of relief: a face sinks 40 mm at most.
    std::fs::write(
        dir.path().join("assets/shared/models/block.prim.ron"),
        BLOCK.replace("(1.0, 1.0, 1.0)", "(1.0, 1.0, 0.1)"),
    )
    .unwrap();
    material(
        dir.path(),
        "maps: (height: \"sprites/stone_h\", relief_mm: 80)",
    );
    // All of it down, so each face asks for the whole 80 mm.
    let path = dir.path().join("assets/shared/sprites/stone_h.png");
    let file = std::fs::File::create(path).unwrap();
    let mut png = png::Encoder::new(file, 4, 4);
    png.set_color(png::ColorType::Grayscale);
    png.set_depth(png::BitDepth::Eight);
    let mut png = png.write_header().unwrap();
    png.write_image_data(&[0; 16]).unwrap();
    png.finish().unwrap();
    let baked = models(dir.path(), Platform::Pc);
    let mesh = Mesh::from_tmdl(&baked["models/block"]).unwrap();
    // The front's and the back's vertices that sank all they may, 40 mm of
    // the 80 asked. (On an edge or a corner, where the other faces take
    // their whole depth, the share of them all is in between.)
    let shares: Vec<u8> = (0..mesh.vertex_count)
        .filter(|&i| (mesh.position(i).z.abs() - 0.01).abs() < 5e-4)
        .map(|i| mesh.march_weight(i))
        .collect();
    assert!(shares.iter().all(|&w| w >= 40), "{shares:?}");
    assert!(shares.iter().any(|w| (120..=136).contains(w)), "{shares:?}");
}
