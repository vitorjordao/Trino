//! `ModelComponent.materials` (issue #177, ADR 0054): one material per
//! submesh of a model. RON, resolve, the exported code, the TSCN v12
//! section, and what a baked scene draws.

use trino_core::scene::{TSCN_BASE_VERSION, TSCN_SURFACES_VERSION};
use trino_core::{
    BakedScene, Color, Mat34, Material, ModelId, ModelParams, Renderer, Shading, SpriteId,
    SubmeshSurface, Transform3,
};
use trino_scene::{
    Entity, Library, MaterialDef, ModelComponent, Prefab, PrefabInstance, Scene, ShadingDef, bake,
    codegen, resolve,
};

fn lib() -> Library {
    let mut lib = Library::default();
    lib.materials.insert(
        "materials/wall".into(),
        MaterialDef {
            tint: [200, 90, 60, 255],
            texture: Some("sprites/wall".into()),
            gloss: 40,
            ..MaterialDef::default()
        },
    );
    lib.materials.insert(
        "materials/roof".into(),
        MaterialDef {
            shading: ShadingDef::Flat,
            double_sided: true,
            texture: Some("sprites/roof".into()),
            ..MaterialDef::default()
        },
    );
    lib
}

fn house(materials: &[&str]) -> Entity {
    Entity::new("house").with_model(ModelComponent {
        materials: materials.iter().map(|m| m.to_string()).collect(),
        ..ModelComponent::new("models/house")
    })
}

fn scene_of(e: Entity) -> Scene {
    let mut s = Scene::new("s");
    s.entities.push(e);
    s
}

#[test]
fn ron_round_trips_and_a_model_without_materials_writes_none() {
    let s = scene_of(house(&["materials/wall", ""]));
    let ron = s.to_ron();
    assert!(ron.contains("materials: ["), "{ron}");
    assert!(ron.contains("\"materials/wall\""), "{ron}");
    assert_eq!(Scene::from_ron(&ron).unwrap(), s);
    // The usual model keeps its RON as it was: no `materials` key.
    let plain = scene_of(Entity::new("a").with_model(ModelComponent::new("models/a")));
    assert!(!plain.to_ron().contains("materials"));
    // A scene written before the field existed still loads.
    let old = plain.to_ron();
    assert_eq!(Scene::from_ron(&old).unwrap(), plain);
}

#[test]
fn resolve_makes_a_surface_per_entry() {
    let lib = lib();
    let r = resolve(
        &scene_of(house(&["materials/wall", "materials/roof"])),
        &lib,
        0.0,
    );
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let item = &r.items[0];
    assert_eq!(item.surfaces.len(), 2);
    let (wall, roof) = (item.surfaces[0], item.surfaces[1]);
    assert_eq!(wall.tint, Color::rgba(200, 90, 60, 255));
    assert_eq!(wall.gloss, 40);
    assert_eq!(wall.texture, Some(SpriteId::from_path("sprites/wall")));
    assert_eq!(roof.shading, Shading::Flat);
    assert!(roof.double_sided);
    assert_eq!(roof.texture, Some(SpriteId::from_path("sprites/roof")));
    // The usual model has none.
    let r = resolve(&scene_of(house(&[])), &lib, 0.0);
    assert!(r.items[0].surfaces.is_empty());
}

#[test]
fn an_empty_entry_keeps_the_models_material_and_the_tint_multiplies() {
    let lib = lib();
    let mut e = house(&["", "materials/roof"]);
    {
        let m = e.model.as_mut().unwrap();
        m.material = Some("materials/wall".into());
        m.tint = Some([128, 255, 255, 255]);
    }
    let r = resolve(&scene_of(e), &lib, 0.0);
    let item = &r.items[0];
    assert_eq!(item.surfaces[0], SubmeshSurface::of(&item.params));
    assert_eq!(
        item.surfaces[0].texture,
        Some(SpriteId::from_path("sprites/wall"))
    );
    // 200 * 128 / 255 and 255 * 128 / 255 (the roof has the default tint).
    assert!(item.surfaces[0].tint.r < 110, "{:?}", item.surfaces[0].tint);
    assert!(item.surfaces[1].tint.r < 140 && item.surfaces[1].tint.r > 120);
}

#[test]
fn unknown_materials_water_and_too_many_entries_warn() {
    let lib = lib();
    let r = resolve(&scene_of(house(&["materials/nope"])), &lib, 0.0);
    assert!(r.warnings.iter().any(|w| w.contains("unknown material")));
    assert_eq!(
        r.items[0].surfaces.len(),
        1,
        "the default surface stands in"
    );

    let mut lib = lib;
    lib.materials.insert(
        "materials/pond".into(),
        MaterialDef {
            water: Some(Default::default()),
            ..MaterialDef::default()
        },
    );
    let r = resolve(&scene_of(house(&["materials/pond"])), &lib, 0.0);
    assert!(
        r.warnings.iter().any(|w| w.contains("water")),
        "{:?}",
        r.warnings
    );
    assert!(r.items[0].params.water.is_none());

    let nine = vec!["materials/wall"; 9];
    let r = resolve(&scene_of(house(&nine)), &lib, 0.0);
    assert!(
        r.warnings.iter().any(|w| w.contains("at most 8")),
        "{:?}",
        r.warnings
    );
    assert_eq!(r.items[0].surfaces.len(), 8);
}

#[test]
fn a_prefab_part_can_carry_materials() {
    let lib = {
        let mut lib = lib();
        let mut root = Entity::new("shack");
        root.children
            .push(house(&["materials/wall", "materials/roof"]));
        lib.prefabs
            .insert("prefabs/shack".into(), Prefab::new(root));
        lib
    };
    let mut inst = Entity::new("shack-1").at([4.0, 0.0, 0.0]);
    inst.prefab = Some(PrefabInstance::new("prefabs/shack"));
    let r = resolve(&scene_of(inst), &lib, 0.0);
    let part = r.items.iter().find(|i| i.name.ends_with("house")).unwrap();
    assert!(part.from_prefab);
    assert_eq!(part.surfaces.len(), 2);
}

#[test]
fn the_exported_code_builds_the_block_the_bake_writes() {
    let lib = lib();
    let s = scene_of(house(&["materials/wall", "materials/roof"]));
    let (code, warnings) = codegen::to_rust(&s, &lib);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(code.contains("surfaces: Some(&node_surfaces(&["), "{code}");
    assert!(code.contains(&format!(
        "SpriteId({:#010x})",
        SpriteId::from_path("sprites/roof").0
    )));
    // A scene without them says `surfaces: None`, and nothing else new.
    let (plain, _) = codegen::to_rust(&scene_of(house(&[])), &lib);
    assert!(plain.contains("surfaces: None,"));
    assert!(!plain.contains("node_surfaces(&["));
}

fn bake_scene(s: &Scene, lib: &Library) -> Vec<u8> {
    let (blob, warnings) = bake::to_tscn(s, lib);
    assert!(warnings.is_empty(), "{warnings:?}");
    blob
}

#[test]
fn a_baked_scene_with_materials_is_v12_and_hands_the_node_its_surfaces() {
    let lib = lib();
    let mut s = Scene::new("s");
    s.entities.push(Entity::new("marker"));
    s.entities
        .push(house(&["materials/wall", "materials/roof"]));
    s.entities
        .push(Entity::new("rock").with_model(ModelComponent::new("models/rock")));
    let blob = bake_scene(&s, &lib);
    assert_eq!(
        u16::from_le_bytes([blob[4], blob[5]]),
        TSCN_SURFACES_VERSION
    );
    let baked = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
    baked.validate_surfaces().unwrap();
    assert_eq!(baked.version(), TSCN_SURFACES_VERSION);
    assert!(baked.node(0).surfaces.is_none());
    assert!(baked.node(2).surfaces.is_none());
    let set = baked.node(1).submesh_surfaces().unwrap();
    let resolved = resolve(&s, &lib, 0.0);
    let want: Vec<SubmeshSurface> = resolved.items[1].surfaces.clone();
    assert_eq!(set.as_slice(), want.as_slice());
}

/// `TRINO_WRITE_SEED=<dir>` writes the fuzz seed `tscn` starts from for v12:
/// `fuzz/seeds/tscn/surfaces_v12`.
#[test]
fn the_fuzz_seed_is_a_v12_scene() {
    let mut s = Scene::new("s");
    s.entities.push(Entity::new("marker"));
    s.entities
        .push(house(&["materials/wall", "materials/roof"]));
    s.entities.push(house(&["materials/roof", ""]));
    let blob = bake_scene(&s, &lib());
    if let Ok(dir) = std::env::var("TRINO_WRITE_SEED") {
        std::fs::write(std::path::PathBuf::from(dir).join("surfaces_v12"), &blob).unwrap();
        return;
    }
    let committed = std::fs::read(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fuzz/seeds/tscn/surfaces_v12"),
    )
    .unwrap();
    assert!(committed == blob, "fuzz/seeds/tscn/surfaces_v12 is stale");
}

#[test]
fn no_materials_no_new_bytes() {
    // The scene's TSCN is the v9 blob it always was.
    let lib = lib();
    let s = scene_of(house(&[]));
    let blob = bake_scene(&s, &lib);
    assert_eq!(u16::from_le_bytes([blob[4], blob[5]]), TSCN_BASE_VERSION);
}

#[test]
fn a_damaged_surfaces_section_reads_as_none_and_validation_says_so() {
    let lib = lib();
    let s = scene_of(house(&["materials/wall", "materials/roof"]));
    let blob = bake_scene(&s, &lib);
    // The section is the last thing in the data table: cut it short.
    let mut short = blob.clone();
    short.truncate(blob.len() - 10);
    // The pointer now leaves the blob.
    let baked = BakedScene::parse(Box::leak(short.into_boxed_slice())).unwrap();
    assert!(baked.node(0).surfaces.is_none());
    assert!(baked.validate_surfaces().is_err());
    // A count past the node's block is refused.
    let mut bad = blob.clone();
    let at = bad.len() - trino_core::scene::NODE_SURFACES_BYTES;
    bad[at] = 9;
    let baked = BakedScene::parse(Box::leak(bad.into_boxed_slice())).unwrap();
    assert!(baked.validate_surfaces().is_err());
    assert!(
        baked
            .node(0)
            .submesh_surfaces()
            .is_some_and(|s| s.as_slice().is_empty())
    );
}

/// Draws what reaches the renderer.
#[derive(Default)]
struct Log(Vec<(ModelId, ModelParams)>);

impl Renderer for Log {
    fn caps(&self) -> &trino_core::Caps {
        &trino_core::Caps::N64
    }
    fn begin_frame(&mut self, _: Color) {}
    fn draw_sprite(&mut self, _: SpriteId, _: trino_core::Vec2, _: &trino_core::SpriteParams) {}
    fn draw_model(&mut self, m: ModelId, _: &Transform3, _: Material, p: &ModelParams) {
        self.0.push((m, *p));
    }
    fn end_frame(&mut self) {}
}

#[test]
fn draw_nodes_draws_one_batch_per_surface_and_resolve_draws_the_same() {
    let lib = lib();
    let mut s = Scene::new("s");
    s.entities
        .push(house(&["materials/wall", "materials/roof"]));
    s.entities
        .push(Entity::new("rock").with_model(ModelComponent::new("models/rock")));
    let blob = bake_scene(&s, &lib);
    let baked = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
    let nodes: Vec<_> = baked.nodes().collect();

    let mut log = Log::default();
    trino_core::scene::draw_nodes(
        &mut log,
        &nodes,
        &Mat34::IDENTITY,
        0.0,
        trino_core::Vec3::ZERO,
    );
    let house_id = ModelId(trino_core::asset_id("models/house"));
    let draws: Vec<u8> = log
        .0
        .iter()
        .filter(|(m, _)| *m == house_id)
        .map(|(_, p)| p.submesh)
        .collect();
    assert_eq!(draws, vec![1, 2], "one batch per surface, in submesh order");
    assert_eq!(log.0.len(), 3, "the rock is one plain draw");
    assert_eq!(log.0[0].1.tint, Color::rgba(200, 90, 60, 255));
    assert_eq!(
        log.0[1].1.texture,
        Some(SpriteId::from_path("sprites/roof"))
    );
    assert_eq!(log.0[2].1.submesh, 0);

    // The editor's draw (`DrawItem::draw_with`) sends the same batches.
    let resolved = resolve(&s, &lib, 0.0);
    let item = &resolved.items[0];
    let mut edit = Log::default();
    item.draw_with(
        &mut edit,
        house_id,
        &Mat34::IDENTITY,
        &item.params,
        &trino_core::scene::NodeAccess::NONE,
    );
    assert_eq!(edit.0.len(), 2);
    assert_eq!((edit.0[0].1.submesh, edit.0[1].1.submesh), (1, 2));
    assert_eq!(edit.0[1].1.texture, log.0[1].1.texture);
}

#[test]
fn an_entry_count_that_is_not_the_submesh_count_warns_once_the_model_is_known() {
    let mut lib = lib();
    // Nothing known about the models (a tool that does not bake): no check.
    let one = scene_of(house(&["materials/wall"]));
    assert!(resolve(&one, &lib, 0.0).warnings.is_empty());
    // With the models' facts: `house` has two submeshes.
    lib.model_bounds
        .insert("models/house".into(), ([0.0; 3], [1.0; 3]));
    lib.model_submeshes.insert("models/house".into(), 2);
    let w = resolve(&one, &lib, 0.0).warnings;
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].contains("1 entries") && w[0].contains("2 submeshes") && w[0].contains("not drawn"),
        "{w:?}"
    );
    let right = scene_of(house(&["materials/wall", "materials/roof"]));
    assert!(resolve(&right, &lib, 0.0).warnings.is_empty());
    let many = scene_of(house(&["materials/wall", "", "materials/roof"]));
    let w = resolve(&many, &lib, 0.0).warnings;
    assert!(w.len() == 1 && w[0].contains("extra entries"), "{w:?}");
    // A model drawn as one batch takes the first entry only.
    lib.model_bounds
        .insert("models/rock".into(), ([0.0; 3], [1.0; 3]));
    let rock = Entity::new("rock").with_model(ModelComponent {
        materials: vec!["materials/wall".into(), "materials/roof".into()],
        ..ModelComponent::new("models/rock")
    });
    let w = resolve(&scene_of(rock), &lib, 0.0).warnings;
    assert!(w.len() == 1 && w[0].contains("submeshes = true"), "{w:?}");
}
