//! Surface palettes (issue #367, ADR 0123) through the bake: the `TPAL`
//! table and its layers on the PC and the Web, `SURF` from a model's
//! surface attributes or its second color set, the consoles' mean colors
//! and tint slots, and the messages.

mod common;

use std::path::{Path, PathBuf};

use common::*;
use trino_asset_pipeline::paint::{Channel, Paint, PaintMesh, Texel, Where, fill};
use trino_asset_pipeline::palette;
use trino_asset_pipeline::products::{
    self, Edit, MapMeshes, MeshSource, Products, Request, SourceMeshes, Stages,
};
use trino_asset_pipeline::record::BakeMode;
use trino_asset_pipeline::texture::bc::{BcFormat, BlockSprite};
use trino_asset_pipeline::texture::ktx2;
use trino_asset_pipeline::{
    LoadedAssets, Manifest, ModelOptions, Platform, bake_all, bake_model, bake_recorded, load_dir,
};
use trino_core::paint::{MaskBlob, own_section};
use trino_core::palette::{PaletteId, SurfacePalette};
use trino_core::render3d::Camera3;
use trino_core::{Color, DEFAULT_LIGHT, Mesh, ModelId, Vec2, Vec3, asset_id};
use trino_scene::budget::{Painted, estimate_painted};
use trino_scene::{Library, Resolved, Scene, Target, resolve_for};

const SIDE: u32 = 16;

/// Vertex `k` sits at x = k, so a baked vertex names its source vertex.
/// Surfaces: 0 plaster, 1 brick.
const ENTRIES: [u8; 6] = [0, 0, 1, 1, 0, 1];
const DIRT: [f32; 6] = [0.0, 0.0, 0.0, 0.0, 1.0, 1.0];
const OCCLUSION: [f32; 6] = [1.0, 0.0, 1.0, 1.0, 1.0, 1.0];

/// Two triangles listed high vertices first (the bake renumbers them), white
/// `COLOR_0`. `attributes` writes `_ENTRY`, `_DIRT` and `_OCCL`; `color1`
/// writes the same as a second color set.
fn write_wall(path: &Path, attributes: bool, color1: bool) {
    write_wall_uv(path, attributes, color1, true);
}

/// With `_ENTRY` values of its own.
fn write_wall_entries(path: &Path, entries: [f32; 6]) {
    write_wall_of(path, Some(entries), false, true);
}

/// The same, with or without `TEXCOORD_0`.
fn write_wall_uv(path: &Path, attributes: bool, color1: bool, uvs: bool) {
    let entries = attributes.then(|| ENTRIES.map(|e| e as f32));
    write_wall_of(path, entries, color1, uvs);
}

fn write_wall_of(path: &Path, entries: Option<[f32; 6]>, color1: bool, uvs: bool) {
    let mut g = Gltf::new();
    let positions: Vec<f32> = (0..6)
        .flat_map(|k| [k as f32, (k % 2) as f32, 0.0])
        .collect();
    let p = g.f32s("VEC3", &positions);
    let n = g.f32s("VEC3", &[0.0, 0.0, 1.0].repeat(6));
    let white = g.f32s("VEC4", &[1.0; 24]);
    let i = g.u16s("SCALAR", &[5, 3, 4, 0, 1, 2]);
    let mut extra = String::new();
    if uvs {
        let uv: Vec<f32> = (0..6).flat_map(|k| [k as f32, (k % 2) as f32]).collect();
        extra += &format!(r#", "TEXCOORD_0": {}"#, g.f32s("VEC2", &uv));
    }
    if let Some(entries) = entries {
        let e = g.f32s("SCALAR", &entries);
        let d = g.f32s("SCALAR", &DIRT);
        let o = g.f32s("SCALAR", &OCCLUSION);
        extra += &format!(r#", "_ENTRY": {e}, "_DIRT": {d}, "_OCCL": {o}"#);
    }
    if color1 {
        let colors: Vec<f32> = (0..6)
            .flat_map(|k| [OCCLUSION[k], ENTRIES[k] as f32 * 16.0 / 255.0, DIRT[k], 1.0])
            .collect();
        let c = g.f32s("VEC4", &colors);
        extra += &format!(r#", "COLOR_1": {c}"#);
    }
    g.write(
        path,
        &format!(
            r#""scene": 0, "scenes": [{{"nodes": [0]}}], "nodes": [{{"mesh": 0}}],
"meshes": [{{"primitives": [{{"attributes":
  {{"POSITION": {p}, "NORMAL": {n}, "COLOR_0": {white}{extra}}}, "indices": {i}}}]}}]"#
        ),
    );
}

const PLASTER: [u8; 4] = [200, 180, 160, 255];
const BRICK: [u8; 4] = [160, 60, 40, 255];

const PALETTE: &str = r##"(
    version: 1,
    span_m: 1.5,
    entries: [
        (index: 0, name: "plaster", color: "sprites/plaster", tint: "walls",
         normal: "sprites/flat_n", orm: "sprites/orm", height: "sprites/h"),
        (index: 1, name: "brick", color: "sprites/brick", maps: "sprites/brick_nrh",
         gloss: 0.5, untile: true, project: true),
    ],
    tints: [(name: "walls", color: "#e8d9b0")],
    dirt: "sprites/dirt",
    dirt_project: true,
    vary: (brightness: 0.1),
)"##;

/// A project with one palette and the walls that name it.
fn project(dir: &Path) -> PathBuf {
    let root = dir.join("assets");
    let sprite = |name: &str, color: [u8; 4]| {
        write_png(
            &root.join(format!("shared/sprites/{name}.png")),
            SIDE,
            SIDE,
            color,
        );
    };
    sprite("plaster", PLASTER);
    sprite("brick", BRICK);
    sprite("brick_nrh", [100, 150, 200, 250]);
    sprite("flat_n", [120, 130, 255, 255]);
    sprite("orm", [255, 90, 0, 255]);
    sprite("h", [60, 60, 60, 255]);
    // Black dirt, fully there.
    sprite("dirt", [0, 0, 0, 255]);
    write_wall(&root.join("shared/models/wall.gltf"), true, false);
    write_wall(&root.join("shared/models/witcher.gltf"), false, true);
    write_wall(&root.join("shared/models/plain.gltf"), false, false);
    std::fs::create_dir_all(root.join("surfaces")).unwrap();
    std::fs::write(root.join("surfaces/town.palette.ron"), PALETTE).unwrap();
    std::fs::write(root.join("manifest.toml"), manifest("")).unwrap();
    root
}

fn manifest(extra: &str) -> String {
    let only = [
        "plaster",
        "brick",
        "brick_nrh",
        "flat_n",
        "orm",
        "h",
        "dirt",
    ]
    .map(|n| format!("[sprites.{n}]\nfile = \"sprites/{n}.png\"\npalette_only = true\n"))
    .concat();
    format!(
        "version = 1\n{only}\
         [palettes.town]\nfile = \"surfaces/town.palette.ron\"\n\
         [models.wall]\nfile = \"models/wall.gltf\"\npalette = \"surfaces/town\"\n\
         [models.witcher]\nfile = \"models/witcher.gltf\"\npalette = \"surfaces/town\"\n\
         surf = \"color1\"\n\
         [models.plain]\nfile = \"models/plain.gltf\"\n{extra}"
    )
}

fn bake(root: &Path, dir: &Path, platform: Platform) -> LoadedAssets {
    let out = dir.join(format!("{platform:?}"));
    bake_all(root, platform, &out).unwrap_or_else(|e| panic!("{e}"));
    load_dir(&out, None).unwrap()
}

fn blob<'a>(loaded: &'a LoadedAssets, logical: &str) -> &'a [u8] {
    let id = asset_id(logical);
    let found = loaded.blobs.iter().find(|b| b.id == id);
    &found.unwrap_or_else(|| panic!("no blob {logical}")).bytes
}

fn model<'a>(loaded: &'a LoadedAssets, name: &str) -> &'a trino_asset_pipeline::LoadedModel {
    let id = asset_id(&format!("models/{name}"));
    loaded.models.iter().find(|m| m.id == id).expect("a model")
}

/// `(source vertex, surface values or None, color, slot)` of a baked model.
fn vertices(tmdl: &[u8]) -> Vec<(usize, Option<[u8; 4]>, Color, u8)> {
    let mesh = Mesh::from_tmdl(tmdl).unwrap();
    (0..mesh.vertex_count)
        .map(|i| {
            (
                mesh.position(i).x as usize,
                mesh.surf(i),
                mesh.color(i),
                mesh.slot(i),
            )
        })
        .collect()
}

#[test]
fn the_pc_bake_writes_the_table_and_every_layer() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let loaded = bake(&root, dir.path(), Platform::Pc);

    let palette = SurfacePalette::parse(blob(&loaded, "surfaces/town")).unwrap();
    assert_eq!(
        (palette.len(), palette.layers(), palette.size()),
        (2, 2, (SIDE, SIDE))
    );
    assert_eq!(palette.span_m(), 1.5);
    assert_eq!(palette.vary().brightness, 0.1);
    assert_eq!(palette.tints()[0], Color::rgb(0xe8, 0xd9, 0xb0));
    assert_eq!(palette.tints()[1], Color::WHITE);
    assert_eq!(palette.dirt().unwrap().0, asset_id("surfaces/town/dirt"));
    let dirt = BlockSprite::parse(blob(&loaded, "surfaces/town/dirt")).unwrap();
    assert_eq!((dirt.width, dirt.height), (SIDE, SIDE));
    let plaster = palette.entry(0).unwrap();
    // A solid image's mean is its color.
    assert_eq!(plaster.mean, Color::rgb(200, 180, 160));
    assert_eq!((plaster.tint, plaster.gloss), (1, 1.0));
    assert_eq!(palette.entry(1).unwrap().tint, 0);
    assert_eq!(palette.entry(1).unwrap().gloss, 0.5);
    let brick = palette.entry(1).unwrap();
    assert!(brick.untile && brick.project && !plaster.untile && !plaster.project);
    assert!(palette.dirt_projected());
    // The model says which palette its surfaces index.
    for name in ["wall", "witcher"] {
        let mesh = Mesh::from_tmdl(&model(&loaded, name).tmdl).unwrap();
        assert_eq!(
            mesh.surf_palette(),
            Some(PaletteId::from_name("surfaces/town")),
            "{name}"
        );
    }

    // Normal x and y, roughness from the ORM's green, height.
    for (layer, texel) in [(0, [120u8, 130, 90, 60]), (1, [100, 150, 200, 250])] {
        let id = palette.maps_layer(layer).unwrap().0;
        assert_eq!(id, asset_id(&format!("surfaces/town/maps/{layer}")));
        let file = blob(&loaded, &format!("surfaces/town/maps/{layer}"));
        let sprite = BlockSprite::parse(file).expect("a TBCS layer");
        assert_eq!((sprite.width, sprite.height), (SIDE, SIDE));
        assert_eq!(sprite.format, BcFormat::Bc7);
        assert!(sprite.traits.chain.is_some(), "layers carry mips");
        assert_eq!(
            sprite.blocks.len() as u64,
            BcFormat::Bc7.chain_bytes(SIDE, SIDE)
        );
        let mut first = [0u8; 16 * 4];
        bcdec_rs::bc7(&sprite.blocks[..16], &mut first, 16);
        for c in 0..4 {
            assert!(
                first[c].abs_diff(texel[c]) <= 2,
                "layer {layer}: {:?} for {texel:?}",
                &first[..4]
            );
        }
    }
    assert!(
        loaded.sprites.is_empty(),
        "a `palette_only` sprite is not baked as a sprite"
    );
}

#[test]
fn a_one_surface_palette_has_two_layers() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    std::fs::write(
        root.join("surfaces/town.palette.ron"),
        r##"(version: 1, entries: [(index: 0, name: "plaster", color: "sprites/plaster")],
             color_format: "BC1")"##,
    )
    .unwrap();
    std::fs::remove_file(root.join("shared/models/wall.gltf")).unwrap();
    for name in ["wall", "witcher"] {
        write_wall(
            &root.join(format!("shared/models/{name}.gltf")),
            false,
            false,
        );
    }
    let loaded = bake(&root, dir.path(), Platform::Pc);
    let palette = SurfacePalette::parse(blob(&loaded, "surfaces/town")).unwrap();
    assert_eq!(palette.layers(), 2);
    assert_eq!(palette.color_layer(0), palette.color_layer(1));
    let color = blob(&loaded, "surfaces/town/color/0");
    assert_eq!(BlockSprite::parse(color).unwrap().format, BcFormat::Bc1);
}

#[test]
fn the_web_bake_writes_ktx2_layers() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let loaded = bake(&root, dir.path(), Platform::Web);
    assert!(SurfacePalette::parse(blob(&loaded, "surfaces/town")).is_ok());
    for layer in ["color/0", "color/1", "maps/0", "maps/1"] {
        let info = ktx2::parse(blob(&loaded, &format!("surfaces/town/{layer}"))).unwrap();
        assert_eq!((info.width, info.height), (SIDE, SIDE), "{layer}");
        assert_eq!(info.mode, trino_asset_pipeline::texture::Ktx2Mode::Uastc);
    }
}

/// The products (merged pieces, decals, plants) read a model as the bake of
/// its platform makes it: with its surfaces on the PC.
#[test]
fn a_products_source_mesh_keeps_its_surfaces() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let manifest = trino_asset_pipeline::Manifest::load(&root.join("manifest.toml")).unwrap();
    let manifest = std::sync::Arc::new(manifest);
    let pc = SourceMeshes::new(&root, Target::Pc, manifest);
    for (name, surfaced) in [("wall", true), ("witcher", true), ("plain", false)] {
        let tmdl = pc.tmdl(&format!("models/{name}")).expect("baked");
        assert_eq!(
            Mesh::from_tmdl(&tmdl).unwrap().has_surf(),
            surfaced,
            "{name}"
        );
    }
}

/// Static merging leaves a palette model as it is: a joined mesh would lose
/// its surfaces. A model without them is merged.
#[test]
fn a_palette_model_is_not_merged() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let loaded = bake(&root, dir.path(), Platform::Pc);
    let manifest = trino_asset_pipeline::Manifest::load(&root.join("manifest.toml")).unwrap();
    let models: std::collections::BTreeMap<_, _> = ["wall", "plain"]
        .map(|n| (format!("models/{n}"), model(&loaded, n).tmdl.clone()))
        .into_iter()
        .collect();
    let lib = Library::default();
    for (name, merged) in [("wall", false), ("plain", true)] {
        let entities: String = (0..4)
            .map(|i| {
                format!(
                    r#"(name: "p{i}", static: true, merge: Always,
                        transform: (pos: ({i}.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
                        model: Some((path: "models/{name}"))),"#
                )
            })
            .collect();
        let text = format!(r#"(version: 18, name: "s", entities: [{entities}])"#);
        let scene = Scene::from_ron(&text).unwrap();
        let resolved = resolve_for(&scene, &lib, 0.0, Target::Pc);
        let meshes = MapMeshes {
            models: &models,
            project: dir.path(),
        };
        let made = products::generate(
            &resolved,
            &Request {
                scene: "s",
                target: Target::Pc,
                lib: &lib,
                manifest: &manifest,
                meshes: &meshes,
                stages: Stages(Stages::MERGE.0),
                cancel: None,
            },
        );
        assert_eq!(!made.models.is_empty(), merged, "{name}: {:?}", made.report);
    }
}

#[test]
fn surface_values_bake_into_surf_through_the_reordering() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let loaded = bake(&root, dir.path(), Platform::Pc);
    for name in ["wall", "witcher"] {
        let mut moved = 0;
        for (i, (source, surf, color, slot)) in
            vertices(&model(&loaded, name).tmdl).into_iter().enumerate()
        {
            moved += usize::from(source != i);
            let want = [
                ENTRIES[source],
                (DIRT[source] * 255.0) as u8,
                (OCCLUSION[source] * 255.0) as u8,
            ];
            let surf = surf.expect("a palette model has SURF");
            assert_eq!(surf[..3], want, "{name}: source vertex {source}");
            // The PC keeps the painted color; no slot.
            assert_eq!((color, slot), (Color::WHITE, 0), "{name}");
        }
        assert!(moved > 0, "the bake reordered vertices");
        // No texture of its own, and the UVs are there to sample by.
        let mesh = Mesh::from_tmdl(&model(&loaded, name).tmdl).unwrap();
        assert!(mesh.has_uvs(), "{name}: TXUV");
    }
    assert!(
        vertices(&model(&loaded, "plain").tmdl)
            .iter()
            .all(|v| v.1.is_none()),
        "a model without a palette has no SURF"
    );
}

/// The color a console's vertex takes: the surface's mean, darkened by the
/// (black) dirt and the occlusion.
fn console_color(source: usize) -> Color {
    let mean = [PLASTER, BRICK][ENTRIES[source] as usize];
    if DIRT[source] > 0.0 || OCCLUSION[source] == 0.0 {
        return Color::rgb(0, 0, 0);
    }
    Color::rgb(mean[0], mean[1], mean[2])
}

#[test]
fn a_console_takes_mean_colors_and_tint_slots() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let pc = bake(&root, dir.path(), Platform::Pc);
    let n64 = bake(&root, dir.path(), Platform::N64);
    assert!(
        !n64.blobs.iter().any(|b| b.logical.starts_with("surfaces/")),
        "a console holds no palette"
    );
    for name in ["wall", "witcher"] {
        let twin = model(&pc, name).graded.as_deref().expect("a console twin");
        for tmdl in [&model(&n64, name).tmdl[..], twin] {
            for (source, surf, color, slot) in vertices(tmdl) {
                assert_eq!(surf, None, "{name}: no SURF on a console");
                assert_eq!(color, console_color(source), "{name}: vertex {source}");
                // Plaster is in the first tint group, brick in none.
                let want = u8::from(ENTRIES[source] == 0);
                assert_eq!(slot, want, "{name}: vertex {source}");
            }
        }
    }
    assert!(model(&pc, "plain").graded.is_none());
}

#[test]
fn a_model_without_a_palette_bakes_as_without_any() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let loaded = bake(&root, dir.path(), Platform::Pc);
    let alone = bake_model(
        &root.join("shared/models/plain.gltf"),
        &ModelOptions::default(),
    )
    .unwrap();
    assert_eq!(model(&loaded, "plain").tmdl, alone);
    // And a palette's surface attributes are ignored without one.
    let wall = bake_model(
        &root.join("shared/models/wall.gltf"),
        &ModelOptions::default(),
    )
    .unwrap();
    assert!(!Mesh::from_tmdl(&wall).unwrap().has_surf());
}

#[test]
fn a_changed_texture_bakes_the_palette_and_the_console_colors_again() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let out = dir.path().join("pc");
    let bake = || {
        bake_recorded(&root, Platform::Pc, &out, 2, BakeMode::Changed)
            .unwrap_or_else(|e| panic!("{e}"));
        load_dir(&out, None).unwrap()
    };
    let mean = |a: &LoadedAssets| {
        let p = SurfacePalette::parse(blob(a, "surfaces/town")).unwrap();
        p.entry(0).unwrap().mean
    };
    let before = bake();
    assert_eq!(mean(&before), Color::rgb(200, 180, 160));
    write_png(
        &root.join("shared/sprites/plaster.png"),
        SIDE,
        SIDE,
        [10, 20, 30, 255],
    );
    let after = bake();
    assert_eq!(mean(&after), Color::rgb(10, 20, 30));
    let twin = model(&after, "wall").graded.as_deref().unwrap();
    assert!(vertices(twin).iter().any(|v| v.2 == Color::rgb(10, 20, 30)));
}

fn error(root: &Path, dir: &Path) -> String {
    bake_all(root, Platform::Pc, &dir.join("out"))
        .expect_err("the bake fails")
        .to_string()
}

#[test]
fn the_messages_name_what_is_wrong() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let palette = |text: &str| {
        std::fs::write(root.join("surfaces/town.palette.ron"), text).unwrap();
    };

    // A vertex names a surface the palette does not have.
    palette(r##"(version: 1, entries: [(index: 0, name: "plaster", color: "sprites/plaster")])"##);
    let e = error(&root, dir.path());
    assert!(e.contains("models/wall"), "{e}");
    assert!(e.contains("index 1 (3 vertices)"), "{e}");
    assert!(e.contains("`surfaces/town` does not have"), "{e}");
    assert!(e.contains("it has 0 `plaster`"), "{e}");

    // No UVs to sample the surfaces by.
    palette(PALETTE);
    let wall = root.join("shared/models/wall.gltf");
    write_wall_uv(&wall, true, false, false);
    let e = error(&root, dir.path());
    assert!(e.contains("wall.gltf") && e.contains("TEXCOORD_0"), "{e}");
    write_wall(&wall, true, false);

    // A texture of another size names its entry.
    palette(PALETTE);
    write_png(
        &root.join("shared/sprites/brick.png"),
        SIDE * 2,
        SIDE * 2,
        BRICK,
    );
    let e = error(&root, dir.path());
    assert!(e.contains("entry `brick` color"), "{e}");
    assert!(e.contains("32×32") && e.contains("16×16"), "{e}");

    // The file's own values.
    palette(r##"(version: 1, entries: [(index: 0, name: "a", color: "plaster", tint: "roof")])"##);
    let e = error(&root, dir.path());
    assert!(e.contains("entries[0].color is `plaster`"), "{e}");
    assert!(e.contains("entries[0].tint `roof`"), "{e}");

    // The manifest's.
    palette(PALETTE);
    for (extra, said) in [
        (
            "[models.bad]\nfile = \"models/plain.gltf\"\npalette = \"surfaces/none\"\n",
            "palette `surfaces/none`",
        ),
        (
            "[models.bad]\nfile = \"models/plain.gltf\"\nsurf = \"color1\"\n",
            "surf needs `palette`",
        ),
        (
            "[models.bad]\nfile = \"models/plain.gltf\"\ntexture = \"sprites/brick\"\n",
            "`palette_only`",
        ),
    ] {
        std::fs::write(root.join("manifest.toml"), manifest(extra)).unwrap();
        let e = error(&root, dir.path());
        assert!(e.contains(said), "{said}: {e}");
    }
}

/// Every byte the bake writes under `dir`, by file name.
fn written(root: &Path, dir: &Path, platform: Platform) -> Vec<(String, Vec<u8>)> {
    let loaded = bake(root, dir, platform);
    let mut out: Vec<(String, Vec<u8>)> = loaded
        .blobs
        .iter()
        .map(|b| (b.logical.clone(), b.bytes.clone()))
        .collect();
    for name in ["wall", "witcher"] {
        out.push((name.into(), model(&loaded, name).tmdl.clone()));
    }
    out.sort();
    out
}

#[test]
fn the_index_names_a_surface_not_its_place_or_name() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let file = root.join("surfaces/town.palette.ron");
    let entry = |index: u8, name: &str, color: &str| {
        format!(r#"(index: {index}, name: "{name}", color: "sprites/{color}")"#)
    };
    let palette = |entries: &[String]| {
        let text = format!("(version: 1, entries: [{}])", entries.join(","));
        std::fs::write(&file, text).unwrap();
    };
    palette(&[entry(0, "plaster", "plaster"), entry(1, "brick", "brick")]);
    let first = written(&root, dir.path(), Platform::Pc);
    let console = written(&root, dir.path(), Platform::N64);

    // Reordered and renamed: not one byte moves.
    palette(&[entry(1, "old brick", "brick"), entry(0, "lime", "plaster")]);
    assert_eq!(written(&root, dir.path(), Platform::Pc), first);
    assert_eq!(written(&root, dir.path(), Platform::N64), console);

    // An entry added in a gap: the walls are as they were.
    palette(&[
        entry(0, "plaster", "plaster"),
        entry(5, "stone", "plaster"),
        entry(1, "brick", "brick"),
    ]);
    let loaded = bake(&root, dir.path(), Platform::Pc);
    let read = SurfacePalette::parse(blob(&loaded, "surfaces/town")).unwrap();
    assert_eq!((read.slots(), read.len(), read.layers()), (6, 3, 3));
    assert!(read.entry(2).is_none());
    assert_eq!(read.entry(5).unwrap().layer, 2);
    assert_eq!(
        read.color_layer(2).unwrap().0,
        asset_id("surfaces/town/color/5")
    );
    let walls = written(&root, dir.path(), Platform::Pc);
    for name in ["wall", "witcher"] {
        let of =
            |files: &[(String, Vec<u8>)]| files.iter().find(|f| f.0 == name).unwrap().1.clone();
        assert_eq!(of(&walls), of(&first), "{name}");
    }

    // An entry the walls use, removed: named with the model and what is left.
    palette(&[entry(0, "plaster", "plaster"), entry(5, "stone", "plaster")]);
    let e = error(&root, dir.path());
    assert!(e.contains("models/wall"), "{e}");
    assert!(e.contains("index 1 (3 vertices)"), "{e}");
    assert!(e.contains("5 `stone`"), "{e}");
}

#[test]
fn an_entry_between_two_surfaces_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    write_wall_entries(
        &root.join("shared/models/wall.gltf"),
        [0.0, 0.5, 1.0, 0.75, 0.0, 1.004],
    );
    let e = error(&root, dir.path());
    assert!(e.contains("2 vertices have an entry between"), "{e}");
}

/// A packed map with relief and noise in every channel, `cell` texels a
/// feature: normal x and y, roughness and height that don't move together,
/// the worst case for a block format with one line of colors per block.
fn noisy_maps(side: u32, cell: u32) -> Vec<u8> {
    // A fixed lattice hash, one value noise per channel.
    let lattice = |x: u32, y: u32, c: u32| {
        let mut h = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77) ^ (c << 13);
        h ^= h >> 15;
        h = h.wrapping_mul(0x2C1B_3C6D);
        (h ^ (h >> 16)) & 255
    };
    let noise = |x: u32, y: u32, c: u32| {
        let (gx, gy, fx, fy) = (x / cell, y / cell, x % cell, y % cell);
        let wrap = side / cell;
        let at = |i: u32, j: u32| lattice((gx + i) % wrap, (gy + j) % wrap, c);
        let top = at(0, 0) * (cell - fx) + at(1, 0) * fx;
        let bottom = at(0, 1) * (cell - fx) + at(1, 1) * fx;
        ((top * (cell - fy) + bottom * fy) / (cell * cell)) as u8
    };
    (0..side * side)
        .flat_map(|i| {
            let (x, y) = (i % side, i / side);
            // A normal's x and y stay near the middle.
            let tilt = |c| 64 + noise(x, y, c) / 2;
            [tilt(0), tilt(1), noise(x, y, 2), noise(x, y, 3)]
        })
        .collect()
}

#[test]
fn the_packed_maps_keep_their_channels_in_bc7() {
    const SIDE: u32 = 128;
    let def = trino_scene::palette::PaletteDef::from_ron(
        r#"(version: 1, entries: [(index: 0, name: "a", color: "sprites/a")])"#,
    )
    .unwrap();
    // Floors 1 dB under what was measured; features of two texels are
    // near noise, which no block format keeps.
    for (cell, floor) in [(8, 36.0), (4, 29.9), (2, 24.0)] {
        let rgba = noisy_maps(SIDE, cell);
        let layer = palette::Layer {
            logical: "surfaces/q/maps/0".into(),
            maps: true,
            bc1: false,
            width: SIDE,
            height: SIDE,
            rgba: &rgba,
        };
        let (file, _) = palette::encode_layer(Platform::Pc, &def, &layer).unwrap();
        let sprite = BlockSprite::parse(&file).unwrap();
        let mut squared = [0.0f64; 4];
        let blocks = (SIDE / 4) as usize;
        for b in 0..blocks * blocks {
            let mut out = [0u8; 64];
            bcdec_rs::bc7(&sprite.blocks[b * 16..b * 16 + 16], &mut out, 16);
            for t in 0..16 {
                let (x, y) = (b % blocks * 4 + t % 4, b / blocks * 4 + t / 4);
                let want = &rgba[(y * SIDE as usize + x) * 4..][..4];
                for c in 0..4 {
                    let d = out[t * 4 + c] as f64 - want[c] as f64;
                    squared[c] += d * d;
                }
            }
        }
        let psnr = squared.map(|s| 10.0 * (255.0 * 255.0 / (s / (SIDE * SIDE) as f64)).log10());
        println!(
            "BC7 packed maps, {cell}-texel features: normal x {:.1} dB, y {:.1} dB, \
             roughness {:.1} dB, height {:.1} dB",
            psnr[0], psnr[1], psnr[2], psnr[3]
        );
        for c in 0..4 {
            assert!(psnr[c] >= floor, "channel {c}: {psnr:?}");
        }
    }
}

/// `scene check` says where a model and its material disagree about the
/// palette, and what the bake of a palette model refuses (issue #367).
#[test]
fn scene_check_names_what_a_palette_model_lacks() {
    use trino_asset_pipeline::scene_check::{Checker, scene_files};
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let write = |file: &str, text: &str| {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "assets/materials/town.material.ron",
        r#"(version: 1, palette: (set: "surfaces/town"))"#,
    );
    write(
        "scenes/street.scene.ron",
        r##"(version: 18, name: "street", entities: [
            (name: "wall", model: Some((path: "models/wall",
                material: Some("materials/town"),
                palette_tint: [(tint: "roof", color: "#ff0000")]))),
            (name: "plain", model: Some((path: "models/plain",
                material: Some("materials/town")))),
        ])"##,
    );
    let said = || {
        let lib = trino_scene::Library::load(dir.path());
        let mut check = Checker::new(dir.path(), &lib);
        for file in scene_files(dir.path()) {
            check.scene_file(&file);
        }
        let lines: Vec<_> = check
            .report
            .problems
            .iter()
            .map(|p| p.message.clone())
            .collect();
        lines.join("\n")
    };
    let has = |text: &str, who: &str, what: &str| {
        text.lines().any(|l| l.contains(who) && l.contains(what))
    };
    let all = said();
    assert!(has(&all, "wall", "`roof` is not a tint group"), "{all}");
    assert!(has(&all, "plain", "names no palette"), "{all}");

    // The palette loses the surface the wall's vertices name.
    std::fs::write(
        root.join("surfaces/town.palette.ron"),
        r##"(version: 1, entries: [(index: 0, name: "plaster", color: "sprites/plaster")])"##,
    )
    .unwrap();
    let all = said();
    assert!(has(&all, "wall", "index 1 (3 vertices)"), "{all}");
}

/// A palette model needs no `texture` to keep its UVs, so the material whose
/// palette it draws with is read, and nothing says otherwise.
#[test]
fn a_correct_palette_scene_checks_with_no_problem() {
    use trino_asset_pipeline::scene_check::{Checker, scene_files};
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let write = |file: &str, text: &str| {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "assets/materials/town.material.ron",
        r#"(version: 1, palette: (set: "surfaces/town"))"#,
    );
    write(
        "scenes/street.scene.ron",
        r##"(version: 18, name: "street", entities: [
            (name: "wall", model: Some((path: "models/wall",
                material: Some("materials/town")))),
        ])"##,
    );
    let lib = trino_scene::Library::load(dir.path());
    let mut check = Checker::new(dir.path(), &lib);
    for file in scene_files(dir.path()) {
        check.scene_file(&file);
    }
    let said: Vec<_> = check
        .report
        .problems
        .iter()
        .map(|p| p.message.clone())
        .collect();
    assert!(said.is_empty(), "{said:?}");

    // A parallax that names no palette is said: its pipeline waits for the
    // frame that draws it.
    write(
        "assets/materials/town.material.ron",
        r#"(version: 1, maps: (height: "sprites/h", relief_mm: 40), parallax: (depth_mm: 40))"#,
    );
    let lib = trino_scene::Library::load(dir.path());
    let mut check = Checker::new(dir.path(), &lib);
    for file in scene_files(dir.path()) {
        check.scene_file(&file);
    }
    assert!(
        (check.report.problems.iter()).any(|p| p.message.contains("no `palette:`")),
        "{:?}",
        check
            .report
            .problems
            .iter()
            .map(|p| &p.message)
            .collect::<Vec<_>>()
    );
}

/// A proxy refuses a palette model for the same reason: it would show its
/// surfaces no more. A model without them gets one.
#[test]
fn a_palette_model_gets_no_proxy() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let loaded = bake(&root, dir.path(), Platform::Pc);
    let manifest = trino_asset_pipeline::Manifest::load(&root.join("manifest.toml")).unwrap();
    let models: std::collections::BTreeMap<_, _> = ["wall", "plain"]
        .map(|n| (format!("models/{n}"), model(&loaded, n).tmdl.clone()))
        .into_iter()
        .collect();
    let lib = Library::default();
    for (name, proxied) in [("wall", false), ("plain", true)] {
        let parts: String = (0..4)
            .map(|i| {
                format!(
                    r#"(name: "p{i}", static: true,
                        transform: (pos: ({i}.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
                        model: Some((path: "models/{name}"))),"#
                )
            })
            .collect();
        let text = format!(
            r#"(version: 18, name: "s", entities: [
                (name: "house", static: true, proxy: Auto, children: [{parts}]),
            ])"#
        );
        let scene = Scene::from_ron(&text).unwrap();
        let resolved = resolve_for(&scene, &lib, 0.0, Target::Pc);
        let meshes = MapMeshes {
            models: &models,
            project: dir.path(),
        };
        let made = products::generate(
            &resolved,
            &Request {
                scene: "s",
                target: Target::Pc,
                lib: &lib,
                manifest: &manifest,
                meshes: &meshes,
                stages: Stages(Stages::PROXIES.0),
                cancel: None,
            },
        );
        assert_eq!(
            !made.models.is_empty(),
            proxied,
            "{name}: {:?}",
            made.report
        );
    }
}

/// An entity's tints are those of the palette its model is drawn with, which
/// the manifest alone or a submesh's material may name.
#[test]
fn a_models_tints_need_no_material_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let write = |file: &str, text: &str| {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "assets/materials/town.material.ron",
        r#"(version: 1, palette: (set: "surfaces/town"))"#,
    );
    let scene = trino_scene::Scene::from_ron(
        r##"(version: 18, name: "street", entities: [
            (name: "bare", model: Some((path: "models/wall",
                palette_tint: [(tint: "walls", color: "#204060")]))),
            (name: "submesh", model: Some((path: "models/plain",
                materials: ["materials/town"],
                palette_tint: [(tint: "walls", color: "#204060")]))),
            (name: "left alone", model: Some((path: "models/wall"))),
        ])"##,
    )
    .unwrap();
    let mut lib = trino_scene::Library::load(dir.path());
    trino_asset_pipeline::manifest_model_facts(&root).fill(&mut lib);
    let found = trino_scene::resolve(&scene, &lib, 0.0);
    let first_tint = |name: &str| {
        let item = found.items.iter().find(|i| i.name == name);
        item.expect("drawn").params.palette.map(|p| p[0])
    };
    let blue = Some(Color::rgb(0x20, 0x40, 0x60));
    assert_eq!(first_tint("bare"), blue, "{:?}", found.warnings);
    assert_eq!(first_tint("submesh"), blue, "{:?}", found.warnings);
    // The file's own tint, with nothing said: a console's colors take it too.
    let own = Some(Color::rgb(0xe8, 0xd9, 0xb0));
    assert_eq!(first_tint("left alone"), own, "{:?}", found.warnings);
}

/// A DirectX normal map is turned as its sprite says, and a map's smaller
/// levels are the plain mean of the stored values: a height of 0 and 255 by
/// turns is 128 from far, not the linear-light mean of two colors.
#[test]
fn the_maps_take_flip_green_and_linear_mips() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let text = manifest("").replace(
        "file = \"sprites/flat_n.png\"\n",
        "file = \"sprites/flat_n.png\"\nkind = \"normal\"\nflip_green = true\n",
    );
    std::fs::write(root.join("manifest.toml"), text).unwrap();
    write_png_with(&root.join("shared/sprites/h.png"), SIDE, SIDE, |x, y| {
        [((x + y) % 2 * 255) as u8; 4]
    });
    let loaded = bake(&root, dir.path(), Platform::Pc);
    let sprite = BlockSprite::parse(blob(&loaded, "surfaces/town/maps/0")).unwrap();
    // Level 0 is `SIDE`² texels, a byte each in BC7.
    let texel = |level1: bool| {
        let at = if level1 { (SIDE * SIDE) as usize } else { 0 };
        let mut out = [0u8; 16 * 4];
        bcdec_rs::bc7(&sprite.blocks[at..at + 16], &mut out, 16);
        [out[0], out[1], out[2], out[3]]
    };
    assert!(
        texel(false)[1].abs_diff(126) <= 3,
        "green turned: {:?}",
        texel(false)
    );
    assert!(
        texel(true)[3].abs_diff(128) <= 3,
        "a plain mean: {:?}",
        texel(true)
    );
}

/// A wall of `models/wall` (or `models/plain`) called `name`, painted by
/// `paint/s/<name>` when `painted`.
fn placed(name: &str, model: &str, painted: bool) -> String {
    let paint = if painted {
        format!(r#", paint: Some("paint/s/{name}")"#)
    } else {
        String::new()
    };
    format!(
        r#"(name: "{name}", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/{model}")){paint}),"#
    )
}

/// `paint/s/<name>`: `value` of `channel` where `condition`, over `tmdl`.
fn paint_file(dir: &Path, name: &str, tmdl: &[u8], strokes: &[(Channel, u8, &str)]) {
    let mesh = PaintMesh::from_tmdl(tmdl).unwrap();
    let mut paint = Paint::new(&mesh);
    for &(channel, value, condition) in strokes {
        let texel = Texel { value, cover: 255 };
        let condition = Where::parse(condition).unwrap();
        assert!(fill(&mut paint, &mesh, channel, texel, Some(&condition)) > 0);
    }
    std::fs::create_dir_all(dir.join("paint/s")).unwrap();
    std::fs::write(dir.join(format!("paint/s/{name}.tpnt")), paint.write()).unwrap();
}

/// The products of a scene of `entities` for `target`, over that platform's
/// baked models.
fn made(
    root: &Path,
    dir: &Path,
    entities: &str,
    loaded: &LoadedAssets,
    target: Target,
) -> (Resolved, Products) {
    let scene = format!(r#"(version: 18, name: "s", entities: [{entities}])"#);
    let scene = Scene::from_ron(&scene).unwrap();
    let models: std::collections::BTreeMap<String, Vec<u8>> = ["wall", "plain", "wall_far"]
        .into_iter()
        .filter(|n| {
            let id = asset_id(&format!("models/{n}"));
            loaded.models.iter().any(|m| m.id == id)
        })
        .map(|n| (format!("models/{n}"), model(loaded, n).tmdl.clone()))
        .collect();
    let meshes = MapMeshes {
        models: &models,
        project: dir,
    };
    let lib = Library::load(dir);
    let manifest = Manifest::load(&root.join("manifest.toml")).unwrap();
    let resolved = resolve_for(&scene, &lib, 0.0, target);
    let req = Request {
        scene: "s",
        target,
        lib: &lib,
        manifest: &manifest,
        meshes: &meshes,
        stages: Stages::ALL,
        cancel: None,
    };
    let out = products::generate(&resolved, &req);
    (resolved, out)
}

/// The edit of the item called `name`.
fn edit<'a>(resolved: &Resolved, made: &'a Products, name: &str) -> Option<&'a Edit> {
    let found = made.edits.iter();
    found
        .into_iter()
        .find(|(i, _)| resolved.items[*i as usize].name == name)
        .map(|(_, e)| e)
}

/// The surfaces the PC bake gives source vertex `k`.
fn own_surf(k: usize) -> [u8; 4] {
    let unit = |v: f32| (v * 255.0) as u8;
    [ENTRIES[k], unit(DIRT[k]), unit(OCCLUSION[k]), 0]
}

#[test]
fn a_pc_mask_over_a_palette_model_starts_from_its_surfaces() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let pc = bake(&root, dir.path(), Platform::Pc);
    let wall = &model(&pc, "wall").tmdl;
    // The plaster at the left becomes brick.
    paint_file(dir.path(), "entry", wall, &[(Channel::Entry, 1, "x < 1.5")]);
    paint_file(dir.path(), "same", wall, &[(Channel::Entry, 0, "x < 1.5")]);
    let entities = [("entry", "wall"), ("same", "wall")]
        .map(|(n, m)| placed(n, m, true))
        .concat();
    let (resolved, out) = made(&root, dir.path(), &entities, &pc, Target::Pc);
    assert_eq!(out.problems, []);
    let Some(Edit::Mask { blob }) = edit(&resolved, &out, "entry") else {
        panic!("{:?}", out.edits);
    };
    let mask = MaskBlob::parse(&out.blobs[*blob].bytes).unwrap();
    for ((source, own, ..), &got) in vertices(wall).into_iter().zip(mask.surf) {
        let mut want = own_surf(source);
        assert_eq!(own, Some(want));
        if source < 2 {
            want[0] = 1;
        }
        assert_eq!(got, want, "vertex {source}");
    }
    // The blob holds the model's own surfaces too, for a console profile.
    let (at, held) = mask.meshes().nth(1).expect("a second section");
    assert_eq!(at, own_section(mask.model));
    let own: Vec<[u8; 4]> = vertices(wall).iter().filter_map(|v| v.1).collect();
    assert_eq!(held, own);
    // Paint that says what the model already does is no mask.
    assert_eq!(edit(&resolved, &out, "same"), None);

    // A model without a palette starts from the plain surface, and paint of
    // the entry alone changes no color on it.
    let plain = &model(&pc, "plain").tmdl;
    paint_file(dir.path(), "bare", plain, &[(Channel::Entry, 1, "x < 1.5")]);
    let entities = placed("bare", "plain", true);
    let (resolved, out) = made(&root, dir.path(), &entities, &pc, Target::Pc);
    let Some(Edit::Mask { blob }) = edit(&resolved, &out, "bare") else {
        panic!("{:?}", out.edits);
    };
    let mask = MaskBlob::parse(&out.blobs[*blob].bytes).unwrap();
    for ((source, ..), &got) in vertices(plain).into_iter().zip(mask.surf) {
        assert_eq!(got, [u8::from(source < 2), 0, 255, 0], "vertex {source}");
    }
    let said: Vec<&String> = (out.report.stages.iter())
        .flat_map(|s| &s.decisions)
        .collect();
    assert!(
        said.iter().any(|d| d.contains("an entry needs a palette")),
        "{said:?}"
    );

    // A surface the palette does not have.
    paint_file(dir.path(), "entry", wall, &[(Channel::Entry, 7, "x < 1.5")]);
    let entities = placed("entry", "wall", true);
    let (_, out) = made(&root, dir.path(), &entities, &pc, Target::Pc);
    assert!(out.edits.is_empty(), "{:?}", out.edits);
    let said = format!("{:?}", out.problems);
    assert!(
        said.contains("surface 7") && said.contains("`brick`"),
        "{said}"
    );
}

#[test]
fn a_console_copy_takes_the_painted_entrys_colors() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let n64 = bake(&root, dir.path(), Platform::N64);
    let pc = bake(&root, dir.path(), Platform::Pc);
    let wall = &model(&pc, "wall").tmdl;
    // The left becomes brick; one brick vertex takes the palette's (black)
    // dirt.
    paint_file(
        dir.path(),
        "entry",
        wall,
        &[
            (Channel::Entry, 1, "x < 1.5"),
            (Channel::Dirt, 255, "x > 1.5"),
        ],
    );
    let entities = placed("entry", "wall", true) + &placed("bare", "wall", false);
    let (resolved, out) = made(&root, dir.path(), &entities, &n64, Target::N64);
    assert_eq!(out.problems, []);
    assert_eq!(edit(&resolved, &out, "bare"), None);
    let Some(Edit::Model { model: copy, .. }) = edit(&resolved, &out, "entry") else {
        panic!("{:?}", out.edits);
    };
    let copied = vertices(&out.models[*copy].tmdl);
    assert_eq!(copied.len(), 6);
    for (source, surf, color, slot) in copied {
        assert_eq!(surf, None, "no SURF on a console");
        // The brick's mean where its occlusion leaves any light, no tint
        // group; black where the palette's dirt now lies.
        let want = match source {
            0 => Color::rgb(BRICK[0], BRICK[1], BRICK[2]),
            _ => Color::rgb(0, 0, 0),
        };
        assert_eq!(color, want, "vertex {source}");
        let tint = u8::from(source >= 2 && ENTRIES[source] == 0);
        assert_eq!(slot, tint, "vertex {source}");
    }
}

/// A level of detail of a burned and painted palette model on the PC: a copy
/// that draws the palette with the painted surfaces, as the burned one does.
#[test]
fn a_level_of_a_burned_pc_palette_model_draws_its_paint() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    write_wall(&root.join("shared/models/wall_far.gltf"), true, false);
    let far = "[models.wall_far]\nfile = \"models/wall_far.gltf\"\npalette = \"surfaces/town\"\n";
    std::fs::write(root.join("manifest.toml"), manifest(far)).unwrap();
    std::fs::create_dir_all(root.join("materials")).unwrap();
    // A gray mark: a burn multiplies, so white would color nothing.
    let mark = "(version: 1, tint: (128, 128, 128, 255))";
    std::fs::write(root.join("materials/mark.material.ron"), mark).unwrap();
    let pc = bake(&root, dir.path(), Platform::Pc);
    let wall = &model(&pc, "wall").tmdl;
    paint_file(dir.path(), "entry", wall, &[(Channel::Entry, 1, "x < 1.5")]);
    let entities = r#"(name: "entry", static: true, transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/wall", lod: [(distance: 10.0, path: Some("models/wall_far"))])), paint: Some("paint/s/entry"), auto_masks: [Wet(below: 0.5)]),
        (name: "mark", static: true, transform: (pos: (2.5, 0.5, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), decal: Some((material: "materials/mark", size: (7.0, 3.0, 0.6))), platforms: (pc: Some((decal: Some(Burn))))),"#;
    let (resolved, out) = made(&root, dir.path(), entities, &pc, Target::Pc);
    assert_eq!(out.problems, []);
    let Some(Edit::Model { lod, .. }) = edit(&resolved, &out, "entry") else {
        panic!("no burned copy: {:?}", out.edits);
    };
    let trino_scene::LodDraw::Model(id, _) = &lod[0].draw else {
        panic!("{:?}", lod[0]);
    };
    let copy = out.models.iter().find(|m| m.id == *id);
    let copy = copy.expect("the level draws a painted copy");
    let level = vertices(&model(&pc, "wall_far").tmdl);
    let mut wet = 0;
    for ((source, own, color, _), got) in level.into_iter().zip(vertices(&copy.tmdl)) {
        let own = own.unwrap();
        let surf = got.1.expect("it draws the palette");
        assert_eq!(
            surf[0],
            if source < 2 { 1 } else { own[0] },
            "vertex {source}"
        );
        assert_eq!(surf[1..3], own[1..3], "vertex {source}");
        wet += u32::from(surf[3] > own[3]);
        let c = [color.r, color.g, color.b, color.a];
        let c = trino_core::paint::wetted_color(c, own[3], surf[3]);
        assert_eq!(
            got.2,
            Color::rgba(c[0], c[1], c[2], c[3]),
            "vertex {source}"
        );
    }
    assert!(wet > 0, "the automatic mask wet something");
    let mesh = Mesh::from_tmdl(&copy.tmdl).unwrap();
    assert_eq!(
        mesh.surf_palette(),
        Some(PaletteId::from_name("surfaces/town"))
    );
}

/// Paint that picks a surface the console folds to the same colors makes no
/// copy: a copy is RAM of the console's.
#[test]
fn a_console_copy_is_made_only_for_colors_that_change() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    // A second brick, which a console can't tell from the first.
    let twin = r#"(index: 2, name: "twin", color: "sprites/brick", maps: "sprites/brick_nrh",
         gloss: 0.5, untile: true, project: true),
    ],
    tints:"#;
    let palette = PALETTE.replacen("],\n    tints:", twin, 1);
    assert_ne!(palette, PALETTE);
    std::fs::write(root.join("surfaces/town.palette.ron"), palette).unwrap();
    let n64 = bake(&root, dir.path(), Platform::N64);
    let pc = bake(&root, dir.path(), Platform::Pc);
    let wall = &model(&pc, "wall").tmdl;
    paint_file(dir.path(), "entry", wall, &[(Channel::Entry, 2, "x > 1.5")]);
    let entities = placed("entry", "wall", true);
    let (resolved, out) = made(&root, dir.path(), &entities, &n64, Target::N64);
    assert_eq!(out.problems, []);
    // (Vertex 4 is plaster: painting it the twin changes its color.)
    let Some(Edit::Model { model: copy, .. }) = edit(&resolved, &out, "entry") else {
        panic!("{:?}", out.edits);
    };
    assert_ne!(out.models[*copy].tmdl, model(&n64, "wall").tmdl);
    // Vertex 5 is brick already, and the only one painted.
    paint_file(dir.path(), "entry", wall, &[(Channel::Entry, 2, "x > 4.5")]);
    let (resolved, out) = made(&root, dir.path(), &entities, &n64, Target::N64);
    assert_eq!(edit(&resolved, &out, "entry"), None, "{:?}", out.edits);
    assert!(out.models.is_empty(), "{:?}", out.models.len());
    let said = format!("{:?}", out.report.stages);
    assert!(said.contains("changes no color here"), "{said}");
}

/// A palette instance's mask is a binding of its draw: the Web's budget counts
/// a call for each mask, and one for those that share it.
#[test]
fn the_web_budget_counts_a_call_per_painted_mask() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let web = bake(&root, dir.path(), Platform::Web);
    let wall = &model(&web, "wall").tmdl;
    // (`c` takes in vertex 4, plaster too: another mask.)
    for (name, upto) in [("a", "x < 1.5"), ("b", "x < 1.5"), ("c", "x < 4.5")] {
        paint_file(dir.path(), name, wall, &[(Channel::Entry, 1, upto)]);
    }
    let entities =
        ["a", "b", "c"].map(|n| placed(n, "wall", true)).concat() + &placed("bare", "wall", false);
    let (mut resolved, out) = made(&root, dir.path(), &entities, &web, Target::Web);
    assert_eq!(out.problems, []);
    assert_eq!(out.blobs.len(), 2, "a and b share a mask");
    let ids = products::apply_with_masks(&mut resolved, &out);
    let blob = |id: u32| {
        let mask = out.blobs.iter().find(|b| b.id == id);
        mask.map(|b| b.bytes.as_slice())
    };
    let painted = Painted {
        ids: &ids,
        blob: &blob,
    };
    let meshes = |id: ModelId| (id.0 == asset_id("models/wall")).then_some(wall.as_slice());
    let camera = Camera3 {
        eye: Vec3::new(2.5, 0.5, 8.0),
        target: Vec3::new(2.5, 0.5, 0.0),
        ..Camera3::DEFAULT
    };
    let screen = Vec2::new(640.0, 480.0);
    let budget = |masks: Painted| {
        let light = DEFAULT_LIGHT;
        estimate_painted(
            &resolved,
            masks,
            &meshes,
            &camera,
            &light,
            screen,
            Target::Web,
        )
    };
    let calls = budget(painted);
    assert_eq!(calls.pc_gpu_draws, 4, "{:?}", calls.paths);
    // The mask of a and b, the mask of c, and the unpainted one.
    assert_eq!(calls.web.calls, 3);
    assert_eq!(budget(Painted::NONE).web.calls, 1);
}

/// A console's painted copy is folded from the masters, which hold more than
/// its baked mesh does: a changed one makes the products again.
#[test]
fn a_console_products_key_holds_the_painted_models_masters() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let n64 = bake(&root, dir.path(), Platform::N64);
    let pc = bake(&root, dir.path(), Platform::Pc);
    let wall = &model(&pc, "wall").tmdl;
    paint_file(dir.path(), "entry", wall, &[(Channel::Entry, 1, "x < 1.5")]);
    let entities = placed("entry", "wall", true);
    let key = || made(&root, dir.path(), &entities, &n64, Target::N64).1.key;
    let before = key();
    assert_eq!(key(), before);
    // (The baked mesh stays as it was: only the master differs.)
    write_wall_entries(
        &root.join("shared/models/wall.gltf"),
        [0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
    );
    assert_ne!(key(), before);
}

/// A glTF that names a file by an escaped name (`%20`) can't be followed:
/// the key still holds the palette, whose entry may be one only the paint uses.
#[test]
fn an_escaped_file_name_keeps_the_palette_in_the_products_key() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let gltf = root.join("shared/models/wall.gltf");
    // Plaster everywhere, and a picture by an escaped name.
    write_wall_entries(&gltf, [0.0; 6]);
    let text = std::fs::read_to_string(&gltf).unwrap();
    let named = text.replacen(
        r#""meshes":"#,
        r#""images": [{"uri": "old%20wall.png"}], "meshes":"#,
        1,
    );
    assert_ne!(named, text);
    std::fs::write(&gltf, named).unwrap();
    write_png(
        &root.join("shared/models/old wall.png"),
        SIDE,
        SIDE,
        PLASTER,
    );
    let n64 = bake(&root, dir.path(), Platform::N64);
    let pc = bake(&root, dir.path(), Platform::Pc);
    let wall = &model(&pc, "wall").tmdl;
    paint_file(dir.path(), "entry", wall, &[(Channel::Entry, 1, "x < 1.5")]);
    let entities = placed("entry", "wall", true);
    let key = || made(&root, dir.path(), &entities, &n64, Target::N64).1.key;
    let before = key();
    assert_eq!(key(), before);
    // The brick's color: no vertex of the model shows it.
    write_png(
        &root.join("shared/sprites/brick.png"),
        SIDE,
        SIDE,
        [10, 200, 30, 255],
    );
    assert_ne!(key(), before);
}

/// One set of source meshes reads a palette, and bakes a model with its
/// surfaces kept, once for all the runs over it.
#[test]
fn the_source_meshes_keep_what_paint_is_folded_from() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let pc = bake(&root, dir.path(), Platform::Pc);
    let wall = &model(&pc, "wall").tmdl;
    paint_file(dir.path(), "entry", wall, &[(Channel::Entry, 1, "x < 1.5")]);
    let manifest = Manifest::load(&root.join("manifest.toml")).unwrap();
    let manifest = std::sync::Arc::new(manifest);
    let meshes = SourceMeshes::new(&root, Target::N64, manifest.clone());
    let scene = format!(
        r#"(version: 18, name: "s", entities: [{}])"#,
        placed("entry", "wall", true)
    );
    let lib = Library::default();
    let resolved = resolve_for(&Scene::from_ron(&scene).unwrap(), &lib, 0.0, Target::N64);
    let run = || {
        let req = Request {
            scene: "s",
            target: Target::N64,
            lib: &lib,
            manifest: &manifest,
            meshes: &meshes,
            stages: Stages::ALL,
            cancel: None,
        };
        products::generate(&resolved, &req)
    };
    let first = run();
    assert_eq!(first.problems, []);
    assert_eq!(first.models.len(), 1);
    std::fs::remove_file(root.join("shared/sprites/brick.png")).unwrap();
    let again = run();
    assert_eq!(again.problems, []);
    assert_eq!(again.models, first.models);
}

#[test]
fn a_copy_of_a_pc_palette_mesh_keeps_its_surfaces() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let pc = bake(&root, dir.path(), Platform::Pc);
    let wall = &model(&pc, "wall").tmdl;
    let copy = trino_asset_pipeline::model::MeshData::from_tmdl(wall).unwrap();
    let again = copy.encode().unwrap();
    assert_eq!(vertices(&again), vertices(wall));
    let mesh = Mesh::from_tmdl(&again).unwrap();
    assert_eq!(
        mesh.surf_palette(),
        Some(PaletteId::from_name("surfaces/town"))
    );
}

/// A relief strip adds vertices to a palette model, and each has the surface,
/// dirt, occlusion and wet of the edge it was cut from (issue #368 over
/// #367).
#[test]
fn a_relief_strip_keeps_a_palette_models_surfaces() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    // A front and a top that meet in one sharp edge; dirty on top only.
    let mut g = Gltf::new();
    let positions = g.f32s(
        "VEC3",
        &[
            0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0, //
            0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0, 1.0, -0.5, 0.0, 1.0, -0.5,
        ],
    );
    let normals = g.f32s(
        "VEC3",
        &[[[0.0, 0.0, 1.0]; 4], [[0.0, 1.0, 0.0]; 4]]
            .as_flattened()
            .concat(),
    );
    let uv = g.f32s("VEC2", &[0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0].repeat(2));
    let entries = g.f32s("SCALAR", &[[0.0; 4], [1.0; 4]].concat());
    let dirt = g.f32s("SCALAR", &[[0.0; 4], [1.0; 4]].concat());
    let open = g.f32s("SCALAR", &[1.0; 8]);
    let indices = g.u16s("SCALAR", &[0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7]);
    g.write(
        &root.join("shared/models/corner.gltf"),
        &format!(
            r#""scene": 0, "scenes": [{{"nodes": [0]}}], "nodes": [{{"mesh": 0}}],
"meshes": [{{"primitives": [{{"attributes":
  {{"POSITION": {positions}, "NORMAL": {normals}, "TEXCOORD_0": {uv},
    "_ENTRY": {entries}, "_DIRT": {dirt}, "_OCCL": {open}}}, "indices": {indices}}}]}}]"#
        ),
    );
    write_png(
        &root.join("shared/sprites/joints.png"),
        SIDE,
        SIDE,
        [0, 0, 0, 255],
    );
    std::fs::create_dir_all(root.join("materials")).unwrap();
    std::fs::write(
        root.join("materials/stone.material.ron"),
        r#"(version: 1, maps: (height: "sprites/joints", relief_mm: 40))"#,
    )
    .unwrap();
    std::fs::write(
        root.join("manifest.toml"),
        manifest(
            "[sprites.joints]\nfile = \"sprites/joints.png\"\nkind = \"height\"\n\
             [models.corner]\nfile = \"models/corner.gltf\"\npalette = \"surfaces/town\"\n\
             relief_edges = { material = \"materials/stone\", width = 0.2, divisions = 4 }\n",
        ),
    )
    .unwrap();
    let loaded = bake(&root, dir.path(), Platform::Pc);
    let cut = vertices(&model(&loaded, "corner").tmdl);
    assert!(cut.len() > 8, "nothing was cut: {}", cut.len());
    // A copy of it (a burned receiver) keeps the strip's weights (`RLFW`).
    let tmdl = &model(&loaded, "corner").tmdl;
    let again = trino_asset_pipeline::model::MeshData::from_tmdl(tmdl).unwrap();
    let again = again.encode().unwrap();
    let weights = |tmdl: &[u8]| {
        let mesh = Mesh::from_tmdl(tmdl).unwrap();
        assert!(mesh.has_march_weights());
        (0..mesh.vertex_count)
            .map(|i| mesh.march_weight(i))
            .collect::<Vec<u8>>()
    };
    assert_eq!(weights(&again), weights(tmdl));
    let surfaces: Vec<[u8; 4]> = cut.iter().map(|v| v.1.expect("a surface")).collect();
    // The entry is one end's or the other's, never a mix of the two.
    for entry in [0, 1] {
        assert!(surfaces.iter().any(|s| s[0] == entry), "no entry {entry}");
    }
    assert!(surfaces.iter().all(|s| s[0] <= 1), "{surfaces:?}");
    assert!(
        surfaces.iter().all(|s| s[2] == surfaces[0][2]),
        "{surfaces:?}"
    );
    // And what each leaves the march: nothing on the strip, all on the face.
    let tmdl = &model(&loaded, "corner").tmdl;
    let mesh = trino_core::render3d::Mesh::from_tmdl(tmdl).expect("a mesh");
    assert!(mesh.has_march_weights());
    let weights: Vec<u8> = (0..mesh.vertex_count)
        .map(|i| mesh.march_weight(i))
        .collect();
    assert!(
        weights.contains(&0) && weights.contains(&255),
        "{weights:?}"
    );
}

#[test]
fn texture_report_lists_a_palette_with_what_it_takes() {
    use trino_asset_pipeline::texture;
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path());
    let entries = texture::report_project(&root, &Platform::ALL).unwrap();
    // The palette is one line; its `palette_only` sprites are none.
    assert_eq!(
        entries
            .iter()
            .map(|e| e.logical.as_str())
            .collect::<Vec<_>>(),
        ["surfaces/town"]
    );
    let of = |platform| {
        let (_, r) = (entries[0].platforms.iter())
            .find(|(p, _)| *p == platform)
            .unwrap();
        r.as_ref().unwrap()
    };
    // A console holds no palette.
    assert_eq!(entries[0].platforms.len(), 2);
    let manifest = Manifest::load(&root.join("manifest.toml")).unwrap();
    let def = palette::load_def(&root, &manifest, "surfaces/town")
        .unwrap()
        .0;
    for (platform, format) in [(Platform::Pc, "BC7"), (Platform::Web, "KTX2-UASTC")] {
        let r = of(platform);
        let held = palette::texture_bytes(&root, &manifest, platform, "surfaces/town").unwrap();
        assert_eq!((r.format.as_str(), r.memory_bytes), (format, held));
        assert_eq!((r.width, r.height, r.levels), (SIDE, SIDE, 3));
        assert!(r.rgba8_bytes() >= 4 * held, "{r:?}");
    }
    assert_eq!(of(Platform::Pc).bytes, of(Platform::Pc).memory_bytes);
    // The Web's bytes are the download: the files the bake writes.
    let loaded = bake(&root, dir.path(), Platform::Web);
    let textures =
        palette::textures(&root, &manifest, Platform::Web, "surfaces/town", &def).unwrap();
    let files: usize = palette::layers("surfaces/town", &textures)
        .iter()
        .map(|l| blob(&loaded, &l.logical).len())
        .sum();
    assert_eq!(of(Platform::Web).bytes, files as u64);
    // Only consoles asked: no line.
    let console = texture::report_project(&root, &[Platform::N64]).unwrap();
    assert_eq!(console.len(), 0);
}
