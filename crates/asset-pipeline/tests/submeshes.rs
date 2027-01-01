//! `submeshes = true` on `[models.*]` (issue #177, ADR 0059): a glTF with
//! several materials bakes to one TMDL with a `SUBM` range per material.

mod common;

use std::path::Path;

use common::{Gltf, write_png};
use trino_asset_pipeline::{
    BakeMode, Manifest, ModelOptions, Platform, bake_all, bake_model, bake_recorded, bake_scene,
    load_dir,
};
use trino_core::render3d::tmdl_section;
use trino_core::{Mesh, SpriteId, Vec3};

/// Three triangles in three primitives: roof (material 1) at x = 2, wall
/// (material 0) at x = 0, and a second roof piece at x = 4. Material 0 is
/// named `wall`, material 1 `roof`; both have UVs.
fn write_house(path: &Path, extra_materials: usize) {
    let mut g = Gltf::new();
    let mut prims = Vec::new();
    let tri = |g: &mut Gltf, x: f32, material: usize| {
        let pos = g.f32s("VEC3", &[x, 0.0, 0.0, x + 1.0, 0.0, 0.0, x, 1.0, 0.0]);
        let nrm = g.f32s("VEC3", &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
        let uv = g.f32s("VEC2", &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
        let idx = g.u16s("SCALAR", &[0, 1, 2]);
        format!(
            "{{\"attributes\": {{\"POSITION\": {pos}, \"NORMAL\": {nrm}, \"TEXCOORD_0\": {uv}}}, \"indices\": {idx}, \"material\": {material}}}"
        )
    };
    prims.push(tri(&mut g, 2.0, 1));
    prims.push(tri(&mut g, 0.0, 0));
    prims.push(tri(&mut g, 4.0, 1));
    for k in 0..extra_materials {
        prims.push(tri(&mut g, 6.0 + k as f32 * 2.0, 2 + k));
    }
    let materials: Vec<String> = (0..2 + extra_materials)
        .map(|i| match i {
            0 => "{\"name\": \"wall\"}".to_string(),
            1 => "{\"name\": \"roof\"}".to_string(),
            n => format!("{{\"name\": \"extra{n}\"}}"),
        })
        .collect();
    g.write(
        path,
        &format!(
            r#""scene": 0, "scenes": [{{"nodes": [0]}}],
"nodes": [{{"name": "house", "mesh": 0}}],
"materials": [{}],
"meshes": [{{"primitives": [{}]}}]"#,
            materials.join(","),
            prims.join(",")
        ),
    );
}

fn opts(submeshes: bool) -> ModelOptions {
    ModelOptions {
        submeshes,
        ..ModelOptions::default()
    }
}

#[test]
fn without_the_option_the_model_bakes_as_one_batch_byte_for_byte() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("house.gltf");
    write_house(&file, 0);
    let plain = bake_model(&file, &opts(false)).unwrap();
    assert!(tmdl_section(&plain, b"SUBM").is_none());
    let mesh = Mesh::from_tmdl(&plain).unwrap();
    assert_eq!((mesh.submesh_count(), mesh.index_count), (0, 9));
    // `textures` without `submeshes` changes nothing either.
    let mut with_textures = opts(false);
    with_textures
        .textures
        .insert("wall".into(), "sprites/wall".into());
    assert_eq!(bake_model(&file, &with_textures).unwrap(), plain);
}

#[test]
fn one_range_per_material_in_material_order() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("house.gltf");
    write_house(&file, 0);
    let blob = bake_model(&file, &opts(true)).unwrap();
    let mesh = Mesh::from_tmdl(&blob).unwrap();
    assert_eq!(mesh.submesh_count(), 2);
    let (wall, roof) = (mesh.submesh(0).unwrap(), mesh.submesh(1).unwrap());
    // Ascending glTF material: the wall (0) first, then the roof (1), which
    // merged its two primitives.
    assert_eq!((wall.material, wall.index_count), (0, 3));
    assert_eq!((roof.material, roof.index_count), (1, 6));
    assert_eq!((wall.first_index, roof.first_index), (0, 3));
    assert_eq!(wall.texture, None, "no texture declared");
    assert!(wall.opaque && roof.opaque);
    // The whole mesh keeps all nine indices and its vertices.
    assert_eq!((mesh.index_count, mesh.vertex_count), (9, 9));

    // Each range's sphere covers its own triangles, not the other's.
    for (i, r) in [wall, roof].into_iter().enumerate() {
        let part = mesh.with_submesh(i as u8 + 1);
        let (c, radius) = r.bounds;
        for k in 0..part.index_count {
            let p = part.position(part.index(k) as usize);
            let d = p - c;
            assert!(d.dot(d).sqrt() <= radius + 1e-4, "submesh {i} vertex {k}");
        }
    }
    let wall_sphere = mesh.submesh(0).unwrap().bounds;
    assert!(
        wall_sphere.0.x < 1.5,
        "the wall's sphere is around x = 0..1"
    );
    // The vertex data is untouched: the same triangles, regrouped.
    let mut xs: Vec<f32> = (0..mesh.vertex_count).map(|i| mesh.position(i).x).collect();
    xs.sort_by(f32::total_cmp);
    assert_eq!(xs.first().copied(), Some(0.0));
    assert_eq!(xs.last().copied(), Some(5.0));
}

#[test]
fn a_texture_per_material_by_name_index_and_default() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("house.gltf");
    write_house(&file, 0);
    let mut o = opts(true);
    o.textures.insert("wall".into(), "sprites/wall".into());
    o.textures.insert("#1".into(), "sprites/roof".into());
    let mesh_blob = bake_model(&file, &o).unwrap();
    let mesh = Mesh::from_tmdl(&mesh_blob).unwrap();
    assert!(mesh.has_uvs());
    assert_eq!(
        mesh.submesh(0).unwrap().texture,
        Some(SpriteId::from_path("sprites/wall"))
    );
    assert_eq!(
        mesh.submesh(1).unwrap().texture,
        Some(SpriteId::from_path("sprites/roof"))
    );
    assert_eq!(
        mesh.default_texture(),
        None,
        "no texture for the whole model"
    );
    assert_eq!(
        mesh.with_submesh(2)
            .texture_for(&trino_core::ModelParams::DEFAULT),
        Some(SpriteId::from_path("sprites/roof"))
    );
    // A material left out takes the model's `texture`.
    let mut o = opts(true);
    o.texture = Some("sprites/base".into());
    o.textures.insert("wall".into(), "sprites/wall".into());
    let blob = bake_model(&file, &o).unwrap();
    let mesh = Mesh::from_tmdl(&blob).unwrap();
    assert_eq!(
        mesh.submesh(1).unwrap().texture,
        None,
        "the range has none of its own: the model's applies at draw time"
    );
    assert_eq!(
        mesh.default_texture(),
        Some(SpriteId::from_path("sprites/base"))
    );
    assert_eq!(
        mesh.with_submesh(2)
            .texture_for(&trino_core::ModelParams::DEFAULT),
        Some(SpriteId::from_path("sprites/base"))
    );
}

#[test]
fn one_material_used_writes_no_section_and_its_texture_is_the_models() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("one.gltf");
    // A glTF whose only primitive uses material 1 (material 0 unused).
    let mut g = Gltf::new();
    let pos = g.f32s("VEC3", &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let nrm = g.f32s("VEC3", &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
    let uv = g.f32s("VEC2", &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
    let idx = g.u16s("SCALAR", &[0, 1, 2]);
    g.write(
        &file,
        &format!(
            r#""scene": 0, "scenes": [{{"nodes": [0]}}],
"nodes": [{{"name": "one", "mesh": 0}}],
"materials": [{{"name": "unused"}}, {{"name": "used"}}],
"meshes": [{{"primitives": [{{"attributes": {{"POSITION": {pos}, "NORMAL": {nrm}, "TEXCOORD_0": {uv}}}, "indices": {idx}, "material": 1}}]}}]"#
        ),
    );
    let mut o = opts(true);
    o.textures.insert("used".into(), "sprites/used".into());
    let blob = bake_model(&file, &o).unwrap();
    assert!(tmdl_section(&blob, b"SUBM").is_none());
    let mesh = Mesh::from_tmdl(&blob).unwrap();
    assert_eq!(mesh.submesh_count(), 0);
    assert_eq!(
        mesh.default_texture(),
        Some(SpriteId::from_path("sprites/used"))
    );
}

#[test]
fn more_than_eight_materials_is_a_bake_error() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("many.gltf");
    write_house(&file, 7); // 2 + 7 = 9 materials
    let err = bake_model(&file, &opts(true)).unwrap_err();
    assert!(
        err.contains("submeshes") || err.contains("materials"),
        "{err}"
    );
    assert!(err.contains('8'), "{err}");
    // Eight is fine.
    write_house(&file, 6);
    let blob = bake_model(&file, &opts(true)).unwrap();
    assert_eq!(Mesh::from_tmdl(&blob).unwrap().submesh_count(), 8);
}

#[test]
fn mirroring_keeps_the_ranges() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("house.gltf");
    write_house(&file, 0);
    let plain = Mesh::from_tmdl(&bake_model(&file, &opts(true)).unwrap())
        .unwrap()
        .submesh(1)
        .unwrap()
        .index_count;
    let mut o = opts(true);
    o.mirror_x = true;
    let blob = bake_model(&file, &o).unwrap();
    let mesh = Mesh::from_tmdl(&blob).unwrap();
    assert_eq!(mesh.submesh_count(), 2);
    assert_eq!(mesh.submesh(1).unwrap().index_count, plain);
    // The wall (x 0..1 in glTF) is at x -1..0 once mirrored; its sphere too.
    let c = mesh.submesh(0).unwrap().bounds.0;
    assert!(c.x < 0.0, "{c:?}");
    let _ = Vec3::ZERO;
}

fn manifest(extra: &str) -> String {
    format!(
        "version = 1\n\n[sprites.wall]\nfile = \"sprites/wall.png\"\n\n[sprites.roof]\nfile = \"sprites/roof.png\"\n\n[models.house]\nfile = \"models/house.gltf\"\n{extra}"
    )
}

#[test]
fn the_manifest_bakes_two_textured_ranges_and_checks_its_keys() {
    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("assets");
    write_house(&assets.join("shared/models/house.gltf"), 0);
    write_png(
        &assets.join("shared/sprites/wall.png"),
        8,
        8,
        [200, 60, 60, 255],
    );
    write_png(
        &assets.join("shared/sprites/roof.png"),
        8,
        8,
        [60, 60, 200, 255],
    );
    let manifest_path = assets.join("manifest.toml");

    // `textures` needs `submeshes`.
    std::fs::write(
        &manifest_path,
        manifest("textures = { wall = \"sprites/wall\" }\n"),
    )
    .unwrap();
    let err = Manifest::load(&manifest_path).unwrap_err();
    assert!(err.contains("submeshes"), "{err}");

    // A texture that is not a sprite of the manifest.
    std::fs::write(
        &manifest_path,
        manifest("submeshes = true\ntextures = { wall = \"sprites/nowhere\" }\n"),
    )
    .unwrap();
    let err = Manifest::load(&manifest_path).unwrap_err();
    assert!(err.contains("sprites/nowhere"), "{err}");

    std::fs::write(
        &manifest_path,
        manifest(
            "submeshes = true\ntextures = { wall = \"sprites/wall\", roof = \"sprites/roof\" }\n",
        ),
    )
    .unwrap();
    let out = dir.path().join("out");
    bake_all(&assets, Platform::Pc, &out).unwrap();
    let loaded = load_dir(&out, None).unwrap();
    let id = trino_core::asset_id("models/house");
    let model = loaded.models.iter().find(|m| m.id == id).unwrap();
    let mesh = Mesh::from_tmdl(&model.tmdl).unwrap();
    assert_eq!(mesh.submesh_count(), 2);
    assert_eq!(
        mesh.submesh(0).unwrap().texture,
        Some(SpriteId::from_path("sprites/wall"))
    );
    assert_eq!(
        mesh.submesh(1).unwrap().texture,
        Some(SpriteId::from_path("sprites/roof"))
    );
}

/// A project whose scene gives each part of the house a material, the house's
/// master with `extra_materials` more than its two.
fn project_with_surfaces(root: &Path, extra_materials: usize, listed: usize) {
    let assets = root.join("assets");
    write_house(&assets.join("shared/models/house.gltf"), extra_materials);
    std::fs::create_dir_all(assets.join("materials")).unwrap();
    std::fs::write(
        assets.join("materials/red.material.ron"),
        "(version: 1, tint: (200, 40, 40, 255))",
    )
    .unwrap();
    std::fs::write(
        assets.join("manifest.toml"),
        "version = 1\n\n[models.house]\nfile = \"models/house.gltf\"\nsubmeshes = true\n\n\
         [scenes.s]\nfile = \"scenes/s.scene.ron\"\n",
    )
    .unwrap();
    let materials = vec!["\"materials/red\""; listed].join(", ");
    std::fs::create_dir_all(root.join("scenes")).unwrap();
    std::fs::write(
        root.join("scenes/s.scene.ron"),
        format!(
            "(version: 12, name: \"s\", entities: [(name: \"a\", \
             model: Some((path: \"models/house\", materials: [{materials}])))])"
        ),
    )
    .unwrap();
}

fn baked_scene(out: &Path) -> Vec<u8> {
    let id = trino_core::asset_id("scenes/s");
    std::fs::read(out.join(format!("{id:08x}.blob"))).unwrap()
}

/// A scene with a material on each submesh bakes, by the manifest's bake and
/// by the bake of the open scene alone (Play), to the same bytes.
#[test]
fn a_scene_with_a_material_per_submesh_bakes() {
    let dir = tempfile::tempdir().unwrap();
    project_with_surfaces(dir.path(), 0, 2);
    let assets = dir.path().join("assets");
    let out = dir.path().join("out");
    let alone = bake_scene(&assets, "scenes/s.scene.ron");
    let all = bake_all(&assets, Platform::Pc, &out).map(|_| baked_scene(&out));
    assert_eq!(alone.unwrap(), all.unwrap());
    // One entry too many is still a mistake, by both.
    project_with_surfaces(dir.path(), 0, 3);
    let e = bake_scene(&assets, "scenes/s.scene.ron").unwrap_err();
    assert!(e.contains("has 2 submeshes"), "{e}");
    let e = bake_all(&assets, Platform::Pc, &out)
        .unwrap_err()
        .to_string();
    assert!(e.contains("has 2 submeshes"), "{e}");
}

/// A glTF material's maps (`[models.x] maps`, issue #365) are what its
/// submesh is shaded by where the scene gives the model no material: by name
/// or index, on the PC and the Web. A material of the scene says its own.
#[test]
fn a_materials_maps_come_with_the_model() {
    use trino_core::{BakedScene, Surface, SurfaceMaps};
    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("assets");
    project_with_surfaces(dir.path(), 0, 0);
    for (name, px) in [
        ("wall_n", [128, 128, 255, 255]),
        ("wall_orm", [255, 200, 0, 255]),
    ] {
        let file = assets.join(format!("shared/sprites/{name}.png"));
        write_png(&file, 8, 8, px);
    }
    let write = |model: &str, entity: &str| {
        let manifest = format!(
            "version = 1\n\n[sprites.wall_n]\nfile = \"sprites/wall_n.png\"\nkind = \"normal\"\n\
             [sprites.wall_orm]\nfile = \"sprites/wall_orm.png\"\nkind = \"orm\"\n\
             [models.house]\nfile = \"models/house.gltf\"\n{model}\n\
             [scenes.s]\nfile = \"scenes/s.scene.ron\"\n"
        );
        std::fs::write(assets.join("manifest.toml"), manifest).unwrap();
        let scene = format!(
            "(version: 12, name: \"s\", entities: [(name: \"a\", \
             model: Some((path: \"models/house\"{entity})))])"
        );
        std::fs::write(dir.path().join("scenes/s.scene.ron"), scene).unwrap();
    };
    let bake = |platform: Platform| {
        let out = dir.path().join(format!("{platform:?}"));
        bake_all(&assets, platform, &out).unwrap_or_else(|e| panic!("{e}"));
        let scene: &'static [u8] = baked_scene(&out).leak();
        let scene = BakedScene::parse(scene).unwrap();
        let sets: Vec<Surface> = scene.surface_sets().iter().collect();
        (sets, scene.node(0).surfaces.is_some())
    };
    let (n, orm) = (
        SpriteId::from_path("sprites/wall_n"),
        SpriteId::from_path("sprites/wall_orm"),
    );
    let none = trino_core::surface_set::NO_MAP;
    let both = Surface::of(SurfaceMaps::new(n, orm));
    let flat = Surface::of(SurfaceMaps::new(n, none));
    let maps = "submeshes = true\nmaps = { \
                wall = { normal = \"sprites/wall_n\", orm = \"sprites/wall_orm\" }, \
                \"#1\" = { normal = \"sprites/wall_n\" } }\n";

    write(maps, "");
    assert_eq!(bake(Platform::Pc), (vec![both, flat], true));
    assert_eq!(bake(Platform::Web), (vec![both, flat], true));
    // The scene's own bake (Play) gives the same bytes.
    let out = dir.path().join("Pc");
    let alone = bake_scene(&assets, "scenes/s.scene.ron").unwrap();
    assert_eq!(alone, baked_scene(&out));
    // The red material has no maps; the empty place keeps the model's own.
    write(maps, ", materials: [\"materials/red\", \"\"]");
    assert_eq!(bake(Platform::Pc), (vec![flat], true));
    write(maps, ", material: Some(\"materials/red\")");
    assert_eq!(bake(Platform::Pc), (vec![], false));
    // Without submeshes the model is one surface, and has its UVs.
    write("maps = { wall = { normal = \"sprites/wall_n\" } }\n", "");
    assert_eq!(bake(Platform::Pc), (vec![flat], true));
    let model = load_dir(&out, None).unwrap().models.remove(0).tmdl;
    assert!(Mesh::from_tmdl(&model).unwrap().has_uvs());
    // A console draws no maps: its model keeps the bytes it had.
    let on = |platform: Platform| {
        let file = assets.join("manifest.toml");
        let opts = Manifest::load(&file).unwrap().models["house"].options_for(platform, "house");
        trino_asset_pipeline::bake_model(&assets.join("shared/models/house.gltf"), &opts).unwrap()
    };
    let [pc, n64, n3ds] = [Platform::Pc, Platform::N64, Platform::N3ds].map(on);
    write("", "");
    assert!(pc.len() > on(Platform::Pc).len());
    assert_eq!(n64, on(Platform::N64));
    assert_eq!(n3ds, on(Platform::N3ds));

    for (wrong, says) in [
        (
            "maps = { wall = {}, roof = {} }",
            vec!["model `house`", "submeshes = true"],
        ),
        (
            "maps = { wall = { normal = \"sprites/gone\" } }",
            vec!["house", "wall", "normal", "sprites/gone", "not a sprite"],
        ),
        (
            "maps = { wall = { orm = \"sprites/wall_n\" } }",
            vec!["wall", "orm", "kind = \"orm\"", "[sprites.wall_n]"],
        ),
    ] {
        write(wrong, "");
        let e = Manifest::load(&assets.join("manifest.toml")).unwrap_err();
        for part in says {
            assert!(e.contains(part), "{e} should say {part}");
        }
    }
}

/// Maps nothing would read are said by `scene check`: a name that is no
/// material of the file, a material on a model without texture coordinates,
/// and, where the project ships on a console, a texture without their shade.
#[test]
fn maps_that_shade_nothing_are_told() {
    use trino_asset_pipeline::scene_check::{Checker, Level, scene_files};
    let dir = tempfile::tempdir().unwrap();
    let (root, assets) = (dir.path(), dir.path().join("assets"));
    project_with_surfaces(root, 0, 0);
    write_png(
        &assets.join("shared/sprites/wall_n.png"),
        8,
        8,
        [128, 128, 255, 255],
    );
    write_png(
        &assets.join("shared/sprites/wall.png"),
        8,
        8,
        [90, 80, 70, 255],
    );
    let material = "(version: 1, texture: Some(\"sprites/wall\"), \
                    maps: (normal: \"sprites/wall_n\"))";
    std::fs::write(assets.join("materials/brick.material.ron"), material).unwrap();
    let says = |model: &str, sprite: &str, material: &str, project: Option<&str>| {
        let manifest = format!(
            "version = 1\n\n[sprites.wall_n]\nfile = \"sprites/wall_n.png\"\nkind = \"normal\"\n\
             [sprites.wall]\nfile = \"sprites/wall.png\"\n{sprite}\n\
             [models.house]\nfile = \"models/house.gltf\"\nsubmeshes = true\n{model}\n\
             [scenes.s]\nfile = \"scenes/s.scene.ron\"\n"
        );
        std::fs::write(assets.join("manifest.toml"), manifest).unwrap();
        let scene = format!(
            "(version: 12, name: \"s\", entities: [(name: \"a\", \
             model: Some((path: \"models/house\"{material})))])"
        );
        std::fs::write(root.join("scenes/s.scene.ron"), scene).unwrap();
        let toml = root.join("trino.toml");
        match project {
            Some(t) => std::fs::write(toml, format!("[project]\nname = \"x\"\n{t}")).unwrap(),
            None => drop(std::fs::remove_file(toml)),
        }
        let mut lib = trino_scene::Library::load(root);
        lib.model_maps = trino_asset_pipeline::manifest_model_facts(&assets).maps;
        let mut check = Checker::new(root, &lib);
        for file in scene_files(root) {
            check.scene_file(&file);
        }
        let all = check.report.problems.into_iter();
        all.map(|p| (p.level == Level::Error, p.entity, p.message))
            .collect::<Vec<_>>()
    };
    let normal = "{ normal = \"sprites/wall_n\" }";
    let brick = ", material: Some(\"materials/brick\")";

    for good in ["wall", "#1", "#default"] {
        let maps = format!("maps = {{ \"{good}\" = {normal} }}");
        assert_eq!(says(&maps, "", "", None), [], "{good}");
    }
    for bad in ["wal", "#7"] {
        let maps = format!("maps = {{ \"{bad}\" = {normal} }}");
        let all = says(&maps, "", "", None);
        assert_eq!(all.len(), 1, "{all:?}");
        let (error, _, m) = &all[0];
        assert!(*error && m.contains("[models.house]") && m.contains(&format!("`{bad}`")));
        assert!(m.contains("house.gltf") && m.contains("wall"), "{m}");
    }

    let all = says("", "", brick, None);
    assert_eq!(all.len(), 1, "{all:?}");
    let (error, entity, m) = &all[0];
    assert!(*error && entity.as_deref() == Some(&[0][..]), "{all:?}");
    assert!(m.contains("`models/house`") && m.contains("texture coordinates"));
    let textured = "texture = \"sprites/wall\"";
    assert_eq!(says(textured, "", brick, None), []);

    let light = "bake_light = { normal = \"sprites/wall_n\" }";
    let all = says(textured, "", brick, Some(""));
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(!all[0].0 && all[0].2.contains("`bake_light` on [sprites.wall]"));
    assert_eq!(says(textured, light, brick, Some("")), []);
    let pc = Some("platforms = [\"pc\", \"web\"]");
    assert_eq!(says(textured, "", brick, pc), []);
}

/// What a glTF's own materials name, for the person who fills `maps` in.
#[test]
fn the_maps_a_gltf_names_are_listed() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("named.gltf");
    let gltf = r#"{"asset": {"version": "2.0"},
"images": [{"uri": "wall_n.png"}, {"name": "packed", "uri": "data:image/png;base64,AAAA"}],
"textures": [{"source": 0}, {"source": 1}],
"materials": [
  {"name": "wall", "normalTexture": {"index": 0}, "occlusionTexture": {"index": 1},
   "pbrMetallicRoughness": {"metallicRoughnessTexture": {"index": 1}}},
  {"name": "plain"},
  {"normalTexture": {"index": 0}}]}"#;
    std::fs::write(&file, gltf).unwrap();
    let named = |field, of: &str| (field, of.to_string());
    let want = vec![
        (
            "wall".to_string(),
            vec![
                named("normalTexture", "wall_n.png"),
                named("metallicRoughnessTexture", "packed"),
                named("occlusionTexture", "packed"),
            ],
        ),
        ("#2".to_string(), vec![named("normalTexture", "wall_n.png")]),
    ];
    assert_eq!(trino_asset_pipeline::gltf_map_names(&file), want);
}

/// A bake that keeps the model from the record still knows its submeshes, and
/// a model that changes how many it has bakes the scene against the new count.
#[test]
fn the_record_keeps_how_many_submeshes_a_model_has() {
    let dir = tempfile::tempdir().unwrap();
    project_with_surfaces(dir.path(), 0, 2);
    let assets = dir.path().join("assets");
    let out = dir.path().join("out");
    let bake = || bake_recorded(&assets, Platform::Pc, &out, 2, BakeMode::Changed);
    bake().unwrap();
    let first = baked_scene(&out);
    let again = bake().unwrap();
    assert!(
        again.entries.iter().all(|e| !e.changed),
        "nothing to write again"
    );
    assert_eq!(baked_scene(&out), first);
    project_with_surfaces(dir.path(), 1, 2);
    let e = bake().unwrap_err().to_string();
    assert!(e.contains("has 3 submeshes"), "{e}");
    project_with_surfaces(dir.path(), 1, 3);
    bake().unwrap();
    assert_ne!(baked_scene(&out), first);
}

/// The graded console bake (`bake_grading`) reads the scene with its own
/// library, which knows the submeshes too.
#[test]
fn a_graded_console_scene_with_a_material_per_submesh_bakes() {
    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("assets");
    let lut = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/shared/luts/selftest.png");
    let graded = |listed| {
        project_with_surfaces(dir.path(), 0, listed);
        std::fs::create_dir_all(assets.join("shared/luts")).unwrap();
        std::fs::copy(&lut, assets.join("shared/luts/warm.png")).unwrap();
        let manifest_path = assets.join("manifest.toml");
        let mut text = std::fs::read_to_string(&manifest_path).unwrap();
        text.push_str("bake_grading = true\n\n[luts.warm]\nfile = \"luts/warm.png\"\n");
        std::fs::write(&manifest_path, text).unwrap();
        let scene_path = dir.path().join("scenes/s.scene.ron");
        let scene = std::fs::read_to_string(&scene_path).unwrap().replace(
            "entities:",
            "environment: (post: Some((grading: Some(\"luts/warm\")))), entities:",
        );
        std::fs::write(&scene_path, scene).unwrap();
        let manifest = Manifest::load(&manifest_path).unwrap();
        let decl = &manifest.scenes["s"];
        [Platform::N64, Platform::N3ds].map(|p| {
            let facts = trino_asset_pipeline::platform_model_facts(&assets, p);
            trino_asset_pipeline::model::bake_console_scene(&assets, &manifest, decl, p, p, &facts)
        })
    };
    for baked in graded(2) {
        baked.unwrap();
    }
    for baked in graded(3) {
        let e = baked.unwrap_err();
        assert!(e.contains("has 2 submeshes"), "{e}");
    }
}

/// A level of detail has its model's submeshes, and an entity that draws the
/// level a material for each, on a console too.
#[test]
fn a_level_named_by_an_entity_takes_a_material_per_submesh() {
    let dir = tempfile::tempdir().unwrap();
    project_with_surfaces(dir.path(), 0, 2);
    let edit = |file: &str, from: &str, to: &str| {
        let at = dir.path().join(file);
        let text = std::fs::read_to_string(&at).unwrap();
        assert!(text.contains(from));
        std::fs::write(at, text.replace(from, to)).unwrap();
    };
    let submeshes = "submeshes = true\n";
    let with = "submeshes = true\nlods = { error = [0.01] }\n";
    edit("assets/manifest.toml", submeshes, with);
    edit("scenes/s.scene.ron", "models/house", "models/house.lod1");
    let assets = dir.path().join("assets");
    for p in [Platform::Pc, Platform::Web, Platform::N64, Platform::N3ds] {
        let facts = trino_asset_pipeline::platform_model_facts(&assets, p);
        assert_eq!(facts.submeshes.get("models/house.lod1"), Some(&2), "{p:?}");
        trino_asset_pipeline::bake_scene_for(&assets, "scenes/s.scene.ron", p).unwrap();
    }
}
