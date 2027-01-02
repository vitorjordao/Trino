//! `palette_tint` in a prefab override (issue #367): one instance of a prefab
//! gets its own colors of a surface palette's tint groups.

use trino_scene::*;

const RED: &str = "#c03020";
const BLUE: &str = "#2040c0";

fn tint(color: &str) -> Vec<PaletteTintDef> {
    vec![PaletteTintDef {
        tint: "walls".into(),
        color: color.into(),
    }]
}

fn house() -> Entity {
    let mut house = Entity::new("house");
    let mut model = ModelComponent::new("models/house");
    model.palette_tint = tint(RED);
    house.model = Some(model);
    house
}

fn library() -> Library {
    let mut lib = Library::default();
    let palette = PaletteDef::from_ron(
        r##"(version: 1, entries: [(index: 0, name: "plaster", color: "sprites/p",
        tint: "walls")], tints: [(name: "walls", color: "#e8d9b0")])"##,
    );
    lib.surface_palettes
        .insert("surfaces/town".into(), palette.unwrap());
    lib.model_palettes
        .insert("models/house".into(), "surfaces/town".into());
    lib.prefabs
        .insert("prefabs/house".into(), Prefab::new(house()));
    lib
}

fn instance(overrides: Vec<Override>) -> Entity {
    let mut e = Entity::new("h");
    let mut of = PrefabInstance::new("prefabs/house");
    of.overrides = overrides;
    e.prefab = Some(of);
    e
}

#[test]
fn an_instance_takes_its_own_palette_tint() {
    let lib = library();
    let mut scene = Scene::new("s");
    scene.entities.push(instance(Vec::new()));
    scene.entities.push(instance(vec![Override {
        palette_tint: tint(BLUE),
        ..Override::default()
    }]));
    let resolved = resolve(&scene, &lib, 0.0);
    assert!(resolved.warnings.is_empty(), "{:?}", resolved.warnings);
    let colors: Vec<_> = resolved
        .items
        .iter()
        .filter_map(|i| i.params.palette)
        .collect();
    assert_eq!(colors.len(), 2);
    let walls = |c: &str| {
        let (colors, problems) = lib.surface_palettes["surfaces/town"].tinted(&tint(c));
        assert!(problems.is_empty(), "{problems:?}");
        colors
    };
    assert_eq!(colors, [walls(RED), walls(BLUE)]);

    // The override is text, and comes back as it was.
    let text = scene.to_ron();
    assert!(text.contains("palette_tint"), "{text}");
    assert_eq!(Scene::from_ron(&text).unwrap(), scene);
}

/// An engine from before palettes reads neither the field nor its absence:
/// the file says the version that has it.
#[test]
fn a_palette_tint_in_an_override_raises_the_files_version() {
    let tinted = || Override {
        palette_tint: tint(BLUE),
        ..Override::default()
    };
    let mut scene = Scene::new("s");
    scene.entities.push(instance(vec![Override::default()]));
    assert_eq!(scene.file_version(), SCENE_BASE_VERSION);
    scene.entities[0] = instance(vec![tinted()]);
    assert_eq!(scene.file_version(), 18);
    let mut base = PrefabInstance::new("prefabs/house");
    base.overrides = vec![tinted()];
    assert_eq!(Prefab::variant(base).file_version(), 15);
}
