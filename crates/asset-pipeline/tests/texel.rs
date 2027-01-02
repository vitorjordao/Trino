//! Texel density of a project (issue #363, ADR 0120): what `model inspect`,
//! `scene check` and `scene budget` measure, through the public API.

mod common;

use std::path::Path;

use common::Gltf;
use trino_asset_pipeline::texel::{self, ProjectArt, Surface, Use};
use trino_asset_pipeline::{Manifest, Platform, bake_model};
use trino_core::math3d::Mat34;
use trino_core::render3d::Mesh;
use trino_core::texel_density::Verdict;
use trino_core::{LayerBlend, ModelParams, SpriteId, SurfaceLayer, SurfaceLayers};
use trino_scene::{Library, Scene, Target};

const ART: &str = "[art]\ntexel_density = { pc = 512, n64 = 32 }\n";

/// A gradient: no part of it repeats.
fn png(path: &Path, w: u32, h: u32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(file, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let v = (x * 255 / w.max(1)) as u8;
            data.extend_from_slice(&[v, (y * 255 / h) as u8, 90, 255]);
        }
    }
    enc.write_header().unwrap().write_image_data(&data).unwrap();
}

/// Two 1 m right triangles facing +Z, material `wall` at x = 0 and `roof`
/// at x = 2, each over one whole repeat of its texture.
fn house(path: &Path) {
    let mut g = Gltf::new();
    let prims: Vec<String> = [(0.0f32, 0usize), (2.0, 1)]
        .into_iter()
        .map(|(x, material)| {
            let pos = g.f32s("VEC3", &[x, 0.0, 0.0, x + 1.0, 0.0, 0.0, x, 1.0, 0.0]);
            let nrm = g.f32s("VEC3", &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
            let uv = g.f32s("VEC2", &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
            let idx = g.u16s("SCALAR", &[0, 1, 2]);
            format!(
                "{{\"attributes\": {{\"POSITION\": {pos}, \"NORMAL\": {nrm}, \
                 \"TEXCOORD_0\": {uv}}}, \"indices\": {idx}, \"material\": {material}}}"
            )
        })
        .collect();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    g.write(
        path,
        &format!(
            r#""scene": 0, "scenes": [{{"nodes": [0]}}],
"nodes": [{{"name": "house", "mesh": 0}}],
"materials": [{{"name": "wall"}}, {{"name": "roof"}}],
"meshes": [{{"primitives": [{}]}}]"#,
            prims.join(",")
        ),
    );
}

fn entity(name: &str, model: &str, x: f32, scale: f32, more: &str) -> String {
    format!(
        "(name: \"{name}\", transform: (pos: ({x:?}, 0.0, 0.0), rot: (0.0, 0.0, 0.0), \
         scale: ({scale:?}, {scale:?}, {scale:?})), model: Some((path: \"{model}\"{more})))"
    )
}

fn scene_text(entities: &[String]) -> String {
    format!(
        "(version: 12, name: \"s\", environment: (camera: (eye: (0.5, 0.5, 4.0), \
         target: (0.5, 0.5, 0.0), fov: 60.0)), entities: [{}])",
        entities.join(", ")
    )
}

/// A project: a 1 m cube textured 512², a two-material house (512² wall,
/// 64² roof), a 64² grain as a detail, and `art` as its `[art]`.
fn project(root: &Path, art: &str) {
    let assets = root.join("assets");
    png(&assets.join("shared/textures/big.png"), 512, 512);
    png(&assets.join("shared/textures/trim.png"), 64, 64);
    png(&assets.join("shared/textures/grain.png"), 64, 64);
    house(&assets.join("shared/models/house.gltf"));
    std::fs::write(
        assets.join("shared/models/cube.prim.ron"),
        "(shape: Box(size: (1.0, 1.0, 1.0)))",
    )
    .unwrap();
    std::fs::create_dir_all(assets.join("materials")).unwrap();
    std::fs::write(
        assets.join("materials/grainy.material.ron"),
        "(version: 1, detail: Some((texture: \"sprites/grain\", scale_log2: 3)))",
    )
    .unwrap();
    std::fs::write(
        assets.join("manifest.toml"),
        format!(
            "version = 1\n{art}\n\
             [sprites.big]\nfile = \"textures/big.png\"\n\
             [sprites.trim]\nfile = \"textures/trim.png\"\n\
             [sprites.grain]\nfile = \"textures/grain.png\"\n\
             [models.cube]\nfile = \"models/cube.prim.ron\"\ntexture = \"sprites/big\"\n\
             [models.house]\nfile = \"models/house.gltf\"\nsubmeshes = true\n\
             textures = {{ wall = \"sprites/big\", roof = \"sprites/trim\" }}\n"
        ),
    )
    .unwrap();
}

fn manifest(root: &Path) -> Result<Manifest, String> {
    Manifest::load(&root.join("assets/manifest.toml"))
}

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap()
}

fn surfaces(root: &Path, target: impl Into<Target>, scene: &str) -> texel::SceneSurfaces {
    let manifest = manifest(root).unwrap();
    let lib = Library::load(root);
    assert!(lib.errors.is_empty(), "{:?}", lib.errors);
    let scene = Scene::from_ron(scene).unwrap();
    let art = ProjectArt::load(&root.join("assets"), &manifest, target.into());
    art.scene(&scene, &lib, &manifest)
}

#[track_caller]
fn near(got: f32, want: f32) {
    assert!((got - want).abs() < want * 1e-4, "{got} is not {want}");
}

#[test]
fn a_one_meter_cube_with_a_512_texture_is_512_px_per_m_and_256_scaled_by_two() {
    let dir = tmp();
    project(dir.path(), ART);
    let m = manifest(dir.path()).unwrap();
    let cube = texel::model(&dir.path().join("assets"), &m, "cube").unwrap();
    let pc = cube.iter().find(|s| s.platform == Platform::Pc).unwrap();
    near(pc.spread.median, 512.0);
    near(pc.spread.p5, 512.0);
    near(pc.spread.p95, 512.0);
    near(pc.spread.stretch, 1.0);
    near(pc.spread.area, 6.0);
    assert_eq!((pc.target, pc.verdict), (Some(512.0), Some(Verdict::Ok)));
    // The N64 holds the same master to its own target.
    let n64 = cube.iter().find(|s| s.platform == Platform::N64).unwrap();
    assert_eq!((n64.target, n64.verdict), (Some(32.0), Some(Verdict::Over)));
    // The 3DS has no target in this project: measured, not judged.
    let n3ds = cube.iter().find(|s| s.platform == Platform::N3ds).unwrap();
    assert_eq!((n3ds.target, n3ds.verdict), (None, None));

    // In a scene, at scale 2, half the density.
    let scene = scene_text(&[entity("big cube", "models/cube", 0.0, 2.0, "")]);
    let s = surfaces(dir.path(), Platform::Pc, &scene);
    let cube = &s.surfaces[0];
    near(cube.spread.median, 256.0);
    near(cube.spread.area, 24.0);
    assert_eq!(cube.verdict, Some(Verdict::Under));
    assert!(cube.screen_px > 10_000.0, "{cube:?}");
    assert_eq!(s.off_target().len(), 1);
}

#[test]
fn a_trim_a_detail_and_a_layer_are_each_reported() {
    let dir = tmp();
    project(dir.path(), ART);
    let scene = scene_text(&[entity(
        "house",
        "models/house",
        0.0,
        1.0,
        ", material: Some(\"materials/grainy\")",
    )]);
    let s = surfaces(dir.path(), Platform::Pc, &scene);
    let of = |submesh: usize, use_: Use| -> &Surface {
        s.surfaces
            .iter()
            .find(|x| x.submesh == submesh && x.use_ == use_)
            .unwrap_or_else(|| panic!("no {submesh} {use_:?}: {:?}", s.surfaces))
    };
    // The wall's 512 texture on target, the trim's own 64 one under it.
    assert_eq!(of(0, Use::Base).texture, "sprites/big");
    near(of(0, Use::Base).spread.median, 512.0);
    assert_eq!(of(1, Use::Base).texture, "sprites/trim");
    near(of(1, Use::Base).spread.median, 64.0);
    assert_eq!(of(1, Use::Base).verdict, Some(Verdict::Under));
    // The detail: 64 texels, 2^3 repeats per meter. Reported, not judged.
    let detail = of(0, Use::Detail);
    assert_eq!(detail.texture, "sprites/grain");
    near(detail.spread.median, 512.0);
    assert_eq!((detail.target, detail.verdict), (None, None));
    assert_eq!(of(1, Use::Detail).texture, "sprites/grain");

    // A surface layer (set in game code): its own repeats, judged.
    let m = manifest(dir.path()).unwrap();
    let decl = &m.models["cube"];
    let source =
        trino_asset_pipeline::resolve_source(&dir.path().join("assets"), Platform::Pc, &decl.file)
            .unwrap();
    let blob = bake_model(&source, &decl.options()).unwrap();
    let mut layers = SurfaceLayers::new(SpriteId::from_path("sprites/grain"), 1.0);
    layers.layers[1] = Some(SurfaceLayer::new(
        SpriteId::from_path("sprites/grain"),
        4.0,
        LayerBlend::Overlay,
    ));
    let mesh = Mesh::from_tmdl(&blob).unwrap();
    let drawn = texel::drawn(mesh, &ModelParams::DEFAULT, &[], Some(&layers), &[]);
    assert_eq!(
        drawn.iter().map(|d| d.use_).collect::<Vec<_>>(),
        [Use::Base, Use::Layer(1)]
    );
    assert!(drawn[1].use_.judged());
    let spread = texel::spread(&drawn[1], &Mat34::IDENTITY, (64, 64)).unwrap();
    near(spread.median, 256.0);
}

/// A material's `layers` are measured where a scene draws them: over a whole
/// model and on one submesh of two, at their own repeats, on the PC and not
/// on a console (which draws the base alone).
#[test]
fn a_materials_layers_are_measured() {
    let dir = tmp();
    project(dir.path(), ART);
    std::fs::write(
        dir.path().join("assets/materials/layered.material.ron"),
        "(version: 1, layers: (slots: [(texture: \"sprites/grain\", scale: 4.0)]))",
    )
    .unwrap();
    // The cube whole, and the house's second material (the roof) alone.
    let scene = scene_text(&[
        entity(
            "cube",
            "models/cube",
            0.0,
            1.0,
            ", material: Some(\"materials/layered\")",
        ),
        entity(
            "house",
            "models/house",
            3.0,
            1.0,
            ", materials: [\"\", \"materials/layered\"]",
        ),
    ]);
    let seen = surfaces(dir.path(), Platform::Pc, &scene);
    let layers: Vec<_> = seen
        .surfaces
        .iter()
        .filter(|s| matches!(s.use_, Use::Layer(_)))
        .map(|s| (s.entity.as_str(), s.submesh, s.texture.as_str()))
        .collect();
    assert_eq!(
        layers,
        [("cube", 0, "sprites/grain"), ("house", 1, "sprites/grain"),]
    );
    // 64 texels four times over a face of 1 m, and held to the target.
    let of = |entity: &str| {
        seen.surfaces
            .iter()
            .find(|s| s.entity == entity && s.use_ == Use::Layer(0))
            .unwrap()
    };
    near(of("cube").spread.median, 256.0);
    assert_eq!(of("cube").target, Some(512.0));
    assert_eq!(of("cube").verdict, Some(Verdict::Under));
    // The N64 draws no layers.
    let n64 = surfaces(dir.path(), Platform::N64, &scene);
    assert!(
        n64.surfaces
            .iter()
            .all(|s| !matches!(s.use_, Use::Layer(_))),
        "{:?}",
        n64.surfaces
    );
}

#[test]
fn a_model_may_have_its_own_target() {
    let dir = tmp();
    project(dir.path(), ART);
    let path = dir.path().join("assets/manifest.toml");
    let text = std::fs::read_to_string(&path).unwrap().replace(
        "texture = \"sprites/big\"\n",
        "texture = \"sprites/big\"\ntexel_density = { n64 = 512 }\n",
    );
    std::fs::write(&path, text).unwrap();
    let m = manifest(dir.path()).unwrap();
    assert_eq!(m.texel_target("models/cube", Platform::N64), Some(512.0));
    // What the model doesn't name is the project's, and the Web follows the
    // PC.
    assert_eq!(m.texel_target("models/cube", Platform::Pc), Some(512.0));
    assert_eq!(m.texel_target("models/cube", Platform::Web), Some(512.0));
    assert_eq!(m.texel_target("models/house", Platform::N64), Some(32.0));
}

#[test]
fn a_project_without_art_is_judged_by_nothing() {
    let dir = tmp();
    project(dir.path(), "");
    let m = manifest(dir.path()).unwrap();
    assert!(!m.judges_texel_density());
    assert_eq!(m.texel_target("models/cube", Platform::Pc), None);
    let scene = scene_text(&[entity("big cube", "models/cube", 0.0, 50.0, "")]);
    let s = surfaces(dir.path(), Platform::Pc, &scene);
    assert!(!s.surfaces.is_empty());
    assert!(s.surfaces.iter().all(|x| x.verdict.is_none()));
    assert!(s.off_target().is_empty());
    // Nor by a model's own target alone.
    let path = dir.path().join("assets/manifest.toml");
    let text = std::fs::read_to_string(&path).unwrap().replace(
        "texture = \"sprites/big\"\n",
        "texture = \"sprites/big\"\ntexel_density = 16\n",
    );
    std::fs::write(&path, text).unwrap();
    assert_eq!(
        manifest(dir.path())
            .unwrap()
            .texel_target("models/cube", Platform::Pc),
        None
    );
}

#[test]
fn off_target_is_worst_first_by_area_on_screen() {
    let dir = tmp();
    project(dir.path(), ART);
    let scene = scene_text(&[
        // Far and small on screen, then near and big: both under.
        entity("far", "models/cube", -3.0, 2.0, ""),
        entity("near", "models/cube", 0.0, 2.5, ""),
        // Behind the camera: off target, covering nothing.
        entity("behind", "models/cube", 40.0, 3.0, ""),
    ]);
    let s = surfaces(dir.path(), Platform::Pc, &scene);
    let order: Vec<&str> = s.off_target().iter().map(|x| x.entity.as_str()).collect();
    assert_eq!(order, ["near", "far", "behind"], "{:?}", s.off_target());
    assert_eq!(s.off_target()[2].screen_px, 0.0);
    assert_eq!(s.off_target()[2].px_per_texel, 0.0);
    assert!(s.off_target()[0].screen_px > s.off_target()[1].screen_px);
    let lines = s.report_lines(usize::MAX, &|_| (1, 1));
    assert!(
        lines[0].starts_with("near (models/cube submesh 0, base sprites/big 512x512): 205 px/m"),
        "{}",
        lines[0]
    );
    assert!(
        lines[0].contains("target 512 (±25 %), under"),
        "{}",
        lines[0]
    );
    // Its UVs don't repeat, so there is no tiling to offer.
    assert!(
        lines[0].ends_with("px on screen, overdraw included; paint it 1024x1024"),
        "{}",
        lines[0]
    );
}

#[test]
fn resizing_help_names_a_size_and_a_tiling() {
    let dir = tmp();
    project(dir.path(), ART);
    let scene = scene_text(&[entity("cube", "models/cube", 0.0, 1.0, "")]);
    let s = surfaces(dir.path(), Platform::N64, &scene);
    let line = &s.report_lines(1, &|_| (1, 1))[0];
    // 512 px/m against 32: a sixteenth of the size.
    assert!(
        line.contains("32x32 at the same tiling gives 32 px/m"),
        "{line}"
    );
    let line = &s.report_lines(1, &|_| (4, 2))[0];
    assert!(
        line.contains("repeats 4x2 within itself: 128x256"),
        "{line}"
    );

    assert_eq!(
        texel::smaller_size((1024, 1024), 1024.0, 512.0),
        Some(((512, 512), 512.0))
    );
    // 1.3 of the target: halving would land further off.
    assert_eq!(texel::smaller_size((1024, 1024), 666.0, 512.0), None);

    // A sixteenth of the target (the core's square root is approximate, so
    // not exactly): sixteen times the side, not thirty-two.
    let scene = scene_text(&[entity("cube", "models/cube", 0.0, 16.0, "")]);
    let s = surfaces(dir.path(), Platform::Pc, &scene);
    let line = &s.report_lines(1, &|_| (1, 1))[0];
    assert!(line.ends_with("; paint it 8192x8192"), "{line}");

    // A picture whose left half is its right half, and one whose isn't.
    let mut two = Vec::new();
    for _y in 0..2 {
        for x in 0..8u8 {
            two.extend_from_slice(&[x % 2, 0, 0, 255]);
        }
    }
    assert_eq!(texel::periods(&two, 8, 2), (4, 2));
    let ramp: Vec<u8> = (0..4 * 4 * 4).map(|i| i as u8).collect();
    assert_eq!(texel::periods(&ramp, 4, 4), (1, 1));
}

#[test]
fn wrong_art_keys_and_values_are_named() {
    let dir = tmp();
    for (art, want) in [
        (
            "[art]\ntexel_density = { ps2 = 4 }",
            "unknown platform `ps2`",
        ),
        (
            "[art]\ntexel_density = { n64 = -1 }",
            "texel_density n64: -1",
        ),
        ("[art]\ntexel_density = 0", "texel_density pc: 0"),
        ("[art]\ntolerance = 1.5", "tolerance: 1.5"),
        ("[art]\nmax_texture = { pc = 0 }", "max_texture pc: 0"),
        (
            "[art]\ntexture_budget_mb = { web = 0 }",
            "texture_budget_mb web: 0",
        ),
        ("[art]\ntexel_densty = 4", "texel_densty"),
    ] {
        project(dir.path(), art);
        let e = manifest(dir.path()).unwrap_err();
        assert!(e.contains(want), "{art}: {e}");
    }
    project(dir.path(), ART);
    let path = dir.path().join("assets/manifest.toml");
    let text = std::fs::read_to_string(&path).unwrap().replace(
        "submeshes = true\n",
        "submeshes = true\ntexel_density = { pc = -5 }\n",
    );
    std::fs::write(&path, text).unwrap();
    let e = manifest(dir.path()).unwrap_err();
    assert!(e.contains("models/house: texel_density pc: -5"), "{e}");
}

/// A 4 m right triangle facing +Z, its UVs over `repeats` of the texture.
fn ground(root: &Path, name: &str, repeats: f32) {
    let mut g = Gltf::new();
    let pos = g.f32s("VEC3", &[-1.5, -1.5, 0.0, 2.5, -1.5, 0.0, -1.5, 2.5, 0.0]);
    let nrm = g.f32s("VEC3", &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
    let uv = g.f32s("VEC2", &[0.0, 0.0, repeats, 0.0, 0.0, repeats]);
    let idx = g.u16s("SCALAR", &[0, 1, 2]);
    g.write(
        &root.join(format!("assets/shared/models/{name}.gltf")),
        &format!(
            r#""scene": 0, "scenes": [{{"nodes": [0]}}], "nodes": [{{"mesh": 0}}],
"meshes": [{{"primitives": [{{"attributes": {{"POSITION": {pos}, "NORMAL": {nrm},
"TEXCOORD_0": {uv}}}, "indices": {idx}}}]}}]"#
        ),
    );
    let path = root.join("assets/manifest.toml");
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str(&format!(
        "[models.{name}]\nfile = \"models/{name}.gltf\"\ntexture = \"sprites/trim\"\n"
    ));
    std::fs::write(path, text).unwrap();
}

#[test]
fn tiling_is_offered_only_where_it_tiles_and_no_size_past_max_texture() {
    let dir = tmp();
    let line = |art: &str, model: &str| {
        project(dir.path(), art);
        ground(dir.path(), "tiled", 4.0);
        ground(dir.path(), "once", 1.0);
        let scene = scene_text(&[entity("g", &format!("models/{model}"), 0.0, 1.0, "")]);
        surfaces(dir.path(), Platform::Pc, &scene).report_lines(1, &|_| (1, 1))[0].clone()
    };
    let limit = format!("{ART}max_texture = {{ pc = 256 }}\n");

    // 64 texels over four repeats of 4 m: 64 px/m against 512.
    let tiled = line(ART, "tiled");
    assert!(
        tiled.ends_with("tile it 8.0 times more often (no new memory), or paint it 512x512"),
        "{tiled}"
    );
    let tiled = line(&limit, "tiled");
    assert!(
        tiled.ends_with("tile it 8.0 times more often (no new memory)"),
        "{tiled}"
    );

    // One repeat: an unwrap or an atlas, which tiling would break.
    let once = line(ART, "once");
    assert!(
        once.ends_with("; paint it 2048x2048") && !once.contains("tile"),
        "{once}"
    );
    let once = line(&limit, "once");
    assert!(
        once.contains("it needs 2048x2048, past max_texture 256") && !once.contains("paint"),
        "{once}"
    );
}

#[test]
fn a_stretched_unwrap_is_larger_than_seen_only_if_its_sparser_axis_is() {
    let dir = tmp();
    project(dir.path(), ART);
    let front = |x: f32| {
        let scene = scene_text(&[entity("cube", "models/cube", 0.0, 1.0, "").replace(
            "scale: (1.0, 1.0, 1.0)",
            &format!("scale: ({x:?}, 1.0, 1.0)"),
        )]);
        surfaces(dir.path(), Platform::Pc, &scene).surfaces[0].px_per_texel
    };
    // Four times as wide: a quarter of the texels per meter along U, so a
    // texel of U covers four times the pixels. (The mean of the two axes
    // only halves.)
    let ratio = front(4.0) / front(1.0);
    assert!((ratio - 4.0).abs() < 0.05, "{ratio}");
}

#[test]
fn a_spread_is_measured_once_per_mesh_and_matrix_and_nothing_unseen_is_covered() {
    let dir = tmp();
    project(dir.path(), ART);
    let mut entities: Vec<String> = (0..10)
        .map(|i| entity(&format!("c{i}"), "models/cube", i as f32 * 0.1, 1.0, ""))
        .collect();
    entities.push(entity("big", "models/cube", 0.0, 2.0, ""));
    // Behind the camera, and far off to a side.
    entities.push(entity("behind", "models/cube", 40.0, 1.0, ""));
    entities.push(entity("aside", "models/cube", 300.0, 2.0, ""));
    let s = surfaces(dir.path(), Platform::Pc, &scene_text(&entities));
    assert_eq!(s.surfaces.len(), 13);
    assert_eq!((s.spreads_measured, s.culled), (2, 2), "{s:?}");
    for x in &s.surfaces[..10] {
        near(x.spread.median, 512.0);
        assert!(x.screen_px > 0.0, "{x:?}");
    }
    assert_eq!(s.surfaces[12].screen_px, 0.0);
    near(s.surfaces[12].spread.median, 256.0);
}

#[test]
fn one_line_stands_for_every_surface_one_change_would_fix() {
    let dir = tmp();
    project(dir.path(), ART);
    let mut many: Vec<String> = (0..12)
        .map(|i| entity(&format!("c{i}"), "models/cube", i as f32 * 0.1, 1.0, ""))
        .collect();
    // The same model and texture on the other side of the target.
    many.push(entity("big", "models/cube", 0.0, 64.0, ""));
    let s = surfaces(dir.path(), Platform::N64, &scene_text(&many));
    let groups = s.off_target_by_model();
    let sizes: Vec<usize> = groups.iter().map(Vec::len).collect();
    assert_eq!(sizes.iter().sum::<usize>(), s.off_target().len());
    assert_eq!(groups.len(), 2, "{sizes:?}");
    let lines = s.model_lines(usize::MAX, &|_| (1, 1));
    assert_eq!(lines.len(), 2);
    let many = lines
        .iter()
        .find(|l| l.contains(", over,"))
        .expect("the small cubes are over");
    assert!(many.ends_with(" (the worst of 12 surfaces)"), "{many}");
    let one = lines
        .iter()
        .find(|l| l.contains(", under,"))
        .expect("the big cube is under");
    assert!(!one.contains("the worst of"), "{one}");
    assert_eq!(s.model_lines(1, &|_| (1, 1)).len(), 1);
}

#[test]
fn a_picture_is_read_once_per_texture_and_only_for_what_is_over() {
    let dir = tmp();
    project(dir.path(), ART);
    let many: Vec<String> = (0..12)
        .map(|i| entity(&format!("c{i}"), "models/cube", i as f32 * 0.1, 1.0, ""))
        .collect();
    let calls = std::cell::Cell::new(0);
    let periods = |_: &str| {
        calls.set(calls.get() + 1);
        (1, 1)
    };
    // 512 px/m against 32 on the N64: all over, one texture.
    let s = surfaces(dir.path(), Platform::N64, &scene_text(&many));
    assert_eq!(s.report_lines(3, &periods).len(), 3);
    assert_eq!(calls.get(), 1);
    // Under target, the picture is not read at all.
    let under = entity("big", "models/cube", 0.0, 4.0, "");
    let s = surfaces(dir.path(), Platform::Pc, &scene_text(&[under]));
    assert_eq!(s.report_lines(3, &periods).len(), 1);
    assert_eq!(calls.get(), 1);

    // Across scenes, one decode a platform.
    let m = manifest(dir.path()).unwrap();
    let assets = dir.path().join("assets");
    let mut known = texel::Periods::default();
    for _ in 0..3 {
        known.get(&assets, &m, "sprites/big", Platform::N64);
        known.get(&assets, &m, "sprites/big", Platform::Pc);
    }
    assert_eq!(known.decodes, 2);
}

#[test]
fn an_expanded_tier_is_measured_with_its_own_variants() {
    let dir = tmp();
    project(dir.path(), ART);
    let scene = scene_text(&[entity("c", "models/cube", 0.0, 1.0, "").replace(
        "name: \"c\",",
        "name: \"c\", platforms: (n64_expanded: Some((model: Some(\"models/house\")))),",
    )]);
    let models = |target: Target| -> Vec<String> {
        let s = surfaces(dir.path(), target, &scene);
        s.surfaces.iter().map(|x| x.model.clone()).collect()
    };
    assert_eq!(models(Target::N64), ["models/cube"]);
    assert_eq!(
        models(Target::N64Expanded),
        ["models/house", "models/house"]
    );
}

/// ADR 0120's cost figure:
/// `cargo test --release -p trino-asset-pipeline --test texel -- --ignored --nocapture`.
#[test]
#[ignore]
fn ten_thousand_entities() {
    let dir = tmp();
    project(dir.path(), ART);
    let entities: Vec<String> = (0..10_000)
        .map(|i| {
            let (x, z) = ((i % 100) as f32 * 2.0 - 100.0, (i / 100) as f32 * -2.0);
            entity(&format!("c{i}"), "models/cube", x, 1.0, "").replace(
                &format!("pos: ({x:?}, 0.0, 0.0)"),
                &format!("pos: ({x:?}, 0.0, {z:?})"),
            )
        })
        .collect();
    let m = manifest(dir.path()).unwrap();
    let lib = Library::load(dir.path());
    let scene = Scene::from_ron(&scene_text(&entities)).unwrap();
    let art = ProjectArt::load(&dir.path().join("assets"), &m, Target::Pc);
    for _ in 0..3 {
        let start = std::time::Instant::now();
        let resolved = trino_scene::resolve_for(&scene, &lib, 0.0, Target::Pc);
        let resolving = start.elapsed();
        let start = std::time::Instant::now();
        let s = art.scene(&scene, &lib, &m);
        println!(
            "10000 entities: {:.1} ms, of which resolve {:.1} ms; {} surfaces, {} spreads, {} culled",
            start.elapsed().as_secs_f64() * 1e3,
            resolving.as_secs_f64() * 1e3,
            s.surfaces.len(),
            s.spreads_measured,
            s.culled
        );
        assert_eq!((resolved.items.len(), s.surfaces.len()), (10_000, 10_000));
        assert_eq!(s.spreads_measured, 1);
        assert!(s.culled > 0);
    }
}

/// `[art] groups` holds the project's target to those groups' models (the
/// engine's own manifest holds the old street alone, ADR 0120 §7).
#[test]
fn art_groups_say_which_models_the_target_holds() {
    let dir = tmp();
    project(
        dir.path(),
        &format!("{ART}groups = [\"street\"]\n[groups.street]\n"),
    );
    let path = dir.path().join("assets/manifest.toml");
    let text = std::fs::read_to_string(&path).unwrap().replace(
        "texture = \"sprites/big\"\n",
        "texture = \"sprites/big\"\ngroups = [\"street\"]\n",
    );
    std::fs::write(&path, &text).unwrap();
    let m = manifest(dir.path()).unwrap();
    assert_eq!(m.texel_target("models/cube", Platform::Pc), Some(512.0));
    assert_eq!(m.texel_target("models/house", Platform::Pc), None);
    // The scene measures both and judges the street's alone.
    let scene = scene_text(&[
        entity("cube", "models/cube", 0.0, 50.0, ""),
        entity("house", "models/house", 3.0, 50.0, ""),
    ]);
    let s = surfaces(dir.path(), Platform::Pc, &scene);
    assert!(s.surfaces.iter().any(|x| x.model == "models/house"));
    for x in &s.surfaces {
        assert_eq!(x.verdict.is_some(), x.model == "models/cube", "{x:?}");
    }
    // A model's own target holds outside the groups.
    let own = text.replace(
        "submeshes = true\n",
        "submeshes = true\ntexel_density = 16\n",
    );
    std::fs::write(&path, own).unwrap();
    let m = manifest(dir.path()).unwrap();
    assert_eq!(m.texel_target("models/house", Platform::Pc), Some(16.0));
    // A group no model is in is a typo, and says so.
    let typo = text.replace("32 }\ngroups = [\"street\"]", "32 }\ngroups = [\"stret\"]");
    assert_ne!(typo, text);
    std::fs::write(&path, typo).unwrap();
    let err = manifest(dir.path()).unwrap_err();
    assert!(err.contains("stret"), "{err}");
}

#[test]
fn art_groups_may_name_boot() {
    let dir = tmp();
    project(
        dir.path(),
        &format!("{ART}groups = [\"boot\"]\n[groups.street]\n"),
    );
    let path = dir.path().join("assets/manifest.toml");
    // The house is in a group of its own, the cube names none: `boot`.
    let text = std::fs::read_to_string(&path).unwrap().replace(
        "submeshes = true\n",
        "submeshes = true\ngroups = [\"street\"]\n",
    );
    std::fs::write(&path, &text).unwrap();
    let m = manifest(dir.path()).unwrap();
    assert_eq!(m.texel_target("models/cube", Platform::Pc), Some(512.0));
    assert_eq!(m.texel_target("models/house", Platform::Pc), None);
    assert_eq!(m.texel_target("models/nothing", Platform::Pc), None);
}

/// A 1 m wall facing +Z of two triangles that name the surfaces `entries`,
/// corner by corner, its UVs one repeat over the meter.
fn painted_wall(path: &Path, entries: [f32; 6]) {
    let mut g = Gltf::new();
    let at = [[0, 0], [1, 0], [0, 1], [1, 0], [1, 1], [0, 1]];
    let positions: Vec<f32> = (at.iter())
        .flat_map(|[x, y]| [*x as f32, *y as f32, 0.0])
        .collect();
    let uvs: Vec<f32> = (at.iter())
        .flat_map(|[x, y]| [*x as f32, *y as f32])
        .collect();
    let p = g.f32s("VEC3", &positions);
    let n = g.f32s("VEC3", &[0.0, 0.0, 1.0].repeat(6));
    let uv = g.f32s("VEC2", &uvs);
    let e = g.f32s("SCALAR", &entries);
    let i = g.u16s("SCALAR", &[0, 1, 2, 3, 4, 5]);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    g.write(
        path,
        &format!(
            r#""scene": 0, "scenes": [{{"nodes": [0]}}], "nodes": [{{"mesh": 0}}],
"meshes": [{{"primitives": [{{"attributes":
  {{"POSITION": {p}, "NORMAL": {n}, "TEXCOORD_0": {uv}, "_ENTRY": {e}}}, "indices": {i}}}]}}]"#
        ),
    );
}

/// A palette of two 256² surfaces: `plaster` on the model's UVs, `brick` on
/// the world's plane, 4 repeats in 2 m. The first triangle is plaster, the
/// second one corner of plaster and two of brick.
fn painted(root: &Path) {
    project(root, ART);
    let assets = root.join("assets");
    for name in ["plaster", "brick"] {
        png(
            &assets.join(format!("shared/textures/{name}.png")),
            256,
            256,
        );
    }
    painted_wall(
        &assets.join("shared/models/painted.gltf"),
        [0.0, 0.0, 0.0, 0.0, 1.0, 1.0],
    );
    std::fs::create_dir_all(assets.join("surfaces")).unwrap();
    std::fs::write(
        assets.join("surfaces/walls.palette.ron"),
        r#"(version: 1, span_m: 2.0, entries: [
            (index: 0, name: "plaster", color: "sprites/plaster"),
            (index: 1, name: "brick", color: "sprites/brick", uv_scale: 4.0, project: true),
        ])"#,
    )
    .unwrap();
    let manifest_path = assets.join("manifest.toml");
    let mut text = std::fs::read_to_string(&manifest_path).unwrap();
    for name in ["plaster", "brick"] {
        text += &format!("[sprites.{name}]\nfile = \"textures/{name}.png\"\npalette_only = true\n");
    }
    text += "[palettes.walls]\nfile = \"surfaces/walls.palette.ron\"\n\
             [models.painted]\nfile = \"models/painted.gltf\"\npalette = \"surfaces/walls\"\n";
    std::fs::write(manifest_path, text).unwrap();
}

#[test]
fn a_palette_model_reports_each_surface_by_its_own_rule() {
    let dir = tmp();
    painted(dir.path());
    let m = manifest(dir.path()).unwrap();
    let wall = texel::model(&dir.path().join("assets"), &m, "painted").unwrap();
    let of = |platform| -> Vec<_> { wall.iter().filter(|s| s.platform == platform).collect() };
    let pc = of(Platform::Pc);
    assert_eq!(
        pc.iter().map(|s| s.use_).collect::<Vec<_>>(),
        [Use::Entry(0), Use::Entry(1)]
    );
    assert_eq!(
        (pc[0].texture.as_str(), pc[1].texture.as_str()),
        ("sprites/plaster", "sprites/brick")
    );
    // One repeat a meter, and one every half meter.
    near(pc[0].spread.median, 256.0);
    near(pc[1].spread.median, 512.0);
    // A triangle of both counts a third for each corner.
    near(pc[0].spread.area, 0.5 + 0.5 / 3.0);
    near(pc[1].spread.area, 1.0 / 3.0);
    assert_eq!(pc[0].verdict, Some(Verdict::Under));
    assert_eq!(pc[1].verdict, Some(Verdict::Ok));
    // A console's model has the colors and no surfaces.
    assert_eq!(of(Platform::N64).len(), 0);

    // Twice as large: half on its UVs, the same on the world.
    let scene = scene_text(&[entity("wall", "models/painted", 0.0, 2.0, "")]);
    let s = surfaces(dir.path(), Platform::Pc, &scene);
    assert_eq!(s.surfaces.len(), 2, "{:?}", s.surfaces);
    assert_eq!(s.surfaces[0].palette.as_deref(), Some("surfaces/walls"));
    near(s.surfaces[0].spread.median, 128.0);
    near(s.surfaces[1].spread.median, 512.0);
    assert!(s.surfaces.iter().all(|x| x.screen_px > 0.0), "{s:?}");
    let off = s.off_target();
    assert_eq!(off.len(), 1, "{off:?}");
    let said = off[0].describe(0.25);
    assert!(said.contains("surface 0 of surfaces/walls"), "{said}");
    let advice = off[0].advice((1, 1), 0.25, None);
    assert!(
        advice.starts_with("raise its `uv_scale` 4.0 times"),
        "{advice}"
    );
}
