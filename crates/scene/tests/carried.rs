//! An entity's `particles` and `camera` (issue #339, ADR 0107): RON, the words
//! of a check, the TSCN of a scene with them and of one without, the exported
//! code, a prefab's parts.

use trino_core::scene::{
    SceneError, TSCN_BASE_VERSION, TSCN_ENV_V16_BYTES, TSCN_ENV_V19_BYTES, TSCN_HEADER,
    TSCN_NODE_BYTES, TSCN_TABLES_VERSION, TscnView,
};
use trino_core::{BakedScene, BlobId, SceneCameras, SceneEffects, Vec3};
use trino_scene::{
    CameraComponent, Entity, Library, ModelComponent, ParticlesComponent, Prefab, PrefabInstance,
    Scene, Target, bake, codegen, resolve, resolve_for,
};

/// A rock, a torch with a fire, a vent that waits, a camera on a mast, a
/// hidden fire, and a brazier from a prefab.
fn scene() -> (Scene, Library) {
    let mut s = Scene::new("camp");
    s.entities
        .push(Entity::new("rock").with_model(ModelComponent::new("models/rock")));
    let mut torch = Entity::new("torch").at([1.0, 2.0, 3.0]);
    torch.particles = Some(ParticlesComponent::new("particles/fire"));
    let mut vent = Entity::new("vent");
    vent.particles = Some(ParticlesComponent {
        playing: false,
        ..ParticlesComponent::new("particles/steam")
    });
    let mut mast = Entity::new("mast").at([0.0, 10.0, 0.0]);
    let mut eye = Entity::new("eye").at([0.0, 1.0, 0.0]);
    eye.transform.rot = [90.0, 0.0, 0.0];
    eye.camera = Some(CameraComponent {
        fov: 45.0,
        near: 0.25,
        far: Some(80.0),
    });
    mast.children.push(eye);
    let mut off = Entity::new("off");
    off.particles = Some(ParticlesComponent::new("particles/fire"));
    off.visible = false;
    let mut brazier = Entity::new("brazier").at([5.0, 0.0, 0.0]);
    brazier.prefab = Some(PrefabInstance::new("prefabs/brazier"));
    s.entities.extend([torch, vent, mast, off, brazier]);

    let mut root = Entity::new("Brazier").with_model(ModelComponent::new("models/bowl"));
    let mut flame = Entity::new("flame").at([0.0, 1.0, 0.0]);
    flame.particles = Some(ParticlesComponent::new("particles/fire"));
    root.children.push(flame);
    let mut lib = Library::default();
    lib.prefabs
        .insert("prefabs/brazier".into(), Prefab::new(root));
    (s, lib)
}

fn baked(target: Target) -> (&'static [u8], BakedScene) {
    let (s, lib) = scene();
    let (blob, warnings) = bake::to_tscn_for(&s, &lib, target);
    assert!(warnings.is_empty(), "{warnings:?}");
    let blob: &'static [u8] = blob.leak();
    (blob, BakedScene::parse(blob).unwrap())
}

fn version(blob: &[u8]) -> u16 {
    u16::from_le_bytes([blob[4], blob[5]])
}

#[test]
fn it_is_written_as_it_was_read() {
    let text = r#"(
    version: 15,
    name: "s",
    entities: [
        (name: "a", particles: Some((effect: "particles/fire"))),
        (name: "b", particles: Some((effect: "particles/fire", playing: false))),
        (name: "c", camera: Some(())),
        (name: "d", camera: Some((fov: 30.0, near: 0.1, far: Some(50.0)))),
    ],
)"#;
    let s = Scene::from_ron(text).unwrap();
    let of = |i: usize| (s.entities[i].particles.clone(), s.entities[i].camera);
    assert_eq!(of(0).0, Some(ParticlesComponent::new("particles/fire")));
    assert!(!of(1).0.unwrap().playing);
    assert_eq!(of(2).1, Some(CameraComponent::default()));
    assert_eq!(of(3).1.unwrap().far, Some(50.0));
    let again = s.to_ron();
    assert!(again.contains("version: 15"), "{again}");
    assert!(!again.contains("playing: true") && !again.contains("far: None"));
    assert_eq!(Scene::from_ron(&again).unwrap(), s);
    assert_eq!(s.to_ron_over(text), text, "saved as it was");
    // A field the engine does not know is refused.
    let typo = text.replace("playing: false", "plays: false");
    assert!(Scene::from_ron(&typo).unwrap_err().contains("plays"));
}

#[test]
fn only_a_file_that_uses_them_has_the_new_version() {
    let (mut s, lib) = scene();
    assert_eq!(s.file_version(), 15);
    s.entities
        .retain(|e| e.name == "rock" || e.name == "brazier");
    assert_eq!(s.file_version(), trino_scene::SCENE_BASE_VERSION);
    // Each of the two alone asks for it, below the root too.
    let mut effect = Entity::new("e");
    effect.particles = Some(ParticlesComponent::new("particles/fire"));
    let mut camera = Entity::new("c");
    camera.camera = Some(CameraComponent::default());
    for one in [effect, camera] {
        let mut alone = Scene::new("s");
        alone.entities.push(one.clone());
        assert_eq!(alone.file_version(), 15, "{}", one.name);
        assert!(alone.to_ron().contains("version: 15"), "{}", one.name);
        let mut parent = Entity::new("parent");
        parent.children.push(one);
        alone.entities = vec![parent.clone()];
        assert_eq!(alone.file_version(), 15);
        assert_eq!(Prefab::new(parent).file_version(), 13);
    }
    let p = &lib.prefabs["prefabs/brazier"];
    assert_eq!(p.file_version(), 13);
    assert_eq!(&Prefab::from_ron(&p.to_ron()).unwrap(), p);
    let mut bare = p.clone();
    bare.root.children.clear();
    assert_eq!(
        bare.file_version(),
        trino_scene::prefab::PREFAB_BASE_VERSION
    );
    // An older file opens as it did.
    let old = "(version: 11, name: \"o\", entities: [(name: \"a\")])";
    let old = Scene::from_ron(old).unwrap();
    assert!(old.entities[0].particles.is_none() && old.entities[0].camera.is_none());
}

#[test]
fn a_check_says_what_is_wrong() {
    let mut s = Scene::new("s");
    let mut a = Entity::new("a");
    a.particles = Some(ParticlesComponent::new("sprites/dot"));
    a.camera = Some(CameraComponent {
        fov: 0.0,
        near: 5.0,
        far: Some(0.5),
    });
    s.entities.push(a);
    let said = resolve(&s, &Library::default(), 0.0).warnings;
    for want in ["`sprites/dot`", "field of view 0", "near 5", "far 0.5"] {
        assert!(
            said.iter().any(|w| w.starts_with("a:") && w.contains(want)),
            "{want}: {said:?}"
        );
    }
    assert_eq!(said.len(), 4);
    // What the runtime gets is still a camera.
    let (blob, _) = bake::to_tscn(&s, &Library::default());
    BakedScene::parse(blob.leak())
        .unwrap()
        .validate_tables()
        .unwrap();
    assert_eq!(s.asset_refs(), ["sprites/dot"]);
}

/// What a check says of a `far` is what the camera does with it.
#[test]
fn what_is_said_of_a_far_is_what_it_does() {
    let with = |near: f32, far: Option<f32>| {
        let c = CameraComponent {
            near,
            far,
            ..CameraComponent::default()
        };
        let said = c.problems();
        assert!(said.len() <= 1, "{said:?}");
        (c.core(0), said.into_iter().next().unwrap_or_default())
    };
    let ahead = |z: f32| Vec3::new(0.0, 0.0, z);
    let shows = |c: &trino_core::SceneCamera, z: f32, radius: f32| {
        c.reaches(&trino_core::Mat34::IDENTITY, ahead(z), radius)
    };
    // No distance ahead: it leaves nothing out, and says so.
    for far in [0.0, -3.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let (c, said) = with(0.1, Some(far));
        assert!(shows(&c, 1e6, 0.5), "{far}");
        assert!(said.contains("leaves nothing out"), "{far}: {said}");
    }
    // Within its near: only what is before the one and past the other.
    for far in [0.05, 0.1] {
        let (c, said) = with(0.1, Some(far));
        assert!(!shows(&c, 1.0, 0.5) && shows(&c, 1.0, 0.99), "{far}");
        let want = format!("far {far}: no further than its near (0.1)");
        assert!(said.contains(&want), "{said}");
    }
    // (By the near it has when it runs: 5 is held to 1.)
    let far_of = |c: CameraComponent| {
        let said = c.problems();
        said.into_iter().filter(|p| p.contains("far")).count()
    };
    let near_5 = |far| CameraComponent {
        near: 5.0,
        far: Some(far),
        ..CameraComponent::default()
    };
    assert_eq!((far_of(near_5(2.0)), far_of(near_5(0.5))), (0, 1));
    // Nothing to say.
    assert_eq!(with(0.1, None).1, "");
    let (c, said) = with(0.1, Some(20.0));
    assert!(said.is_empty() && !shows(&c, 21.0, 0.5) && shows(&c, 20.0, 0.5));
}

/// The blob has what the scene has, on the nodes that carry it.
#[test]
fn the_blob_holds_them() {
    for target in Target::ALL {
        let (blob, b) = baked(target);
        assert_eq!(version(blob), TSCN_TABLES_VERSION);
        b.validate_tables().unwrap();
        TscnView::parse(blob).unwrap().validate_tables().unwrap();
        // (The sections it has not are no damage.)
        b.validate_props().unwrap();
        b.validate_surfaces().unwrap();
        let name = |n: u32| b.node(n as usize).name;
        let effects: Vec<_> = b
            .effects()
            .iter()
            .map(|e| (name(e.node), e.effect, e.playing))
            .collect();
        let fire = BlobId::from_path("particles/fire");
        assert_eq!(
            effects,
            [
                ("torch", fire, true),
                ("vent", BlobId::from_path("particles/steam"), false),
                ("brazier/Brazier/flame", fire, true),
            ],
            "the hidden one is not there"
        );
        assert_eq!(b.cameras().len(), 1);
        let c = b.cameras().iter().next().unwrap();
        assert_eq!(name(c.node), "mast/eye");
        assert_eq!((c.fov_y, c.near, c.far), (45f32.to_radians(), 0.25, 80.0));
        let view = c.at(&b.node(c.node as usize).matrix);
        assert_eq!(view.eye, Vec3::new(0.0, 11.0, 0.0));
        let ahead = (view.target - view.eye).normalized();
        assert!((ahead.y + 1.0).abs() < 1e-3, "down: {ahead:?}");
        assert!((view.up.z - 1.0).abs() < 1e-3, "{:?}", view.up);
    }
}

/// Nothing of what was there moves: the same nodes, 24 bytes of environment
/// for the lights' pointer and these two, and the sections.
#[test]
fn the_rest_of_the_blob_is_what_it_was() {
    let mut plain = Scene::new("s");
    for n in ["a", "b", "c"] {
        plain
            .entities
            .push(Entity::new(n).with_model(ModelComponent::new("models/a")));
    }
    let mut with = plain.clone();
    with.entities[1].particles = Some(ParticlesComponent::new("particles/fire"));
    with.entities[1].camera = Some(CameraComponent::default());
    let bake = |s: &Scene| bake::to_tscn(s, &Library::default()).0;
    let (before, after) = (bake(&plain), bake(&with));
    assert_eq!(version(&before), TSCN_BASE_VERSION);
    assert_eq!(version(&after), TSCN_TABLES_VERSION);
    let env = trino_core::scene::TSCN_ENV_BYTES;
    let nodes = |b: &[u8], env: usize| {
        b[TSCN_HEADER + env..TSCN_HEADER + env + 3 * TSCN_NODE_BYTES].to_vec()
    };
    assert!(nodes(&before, env) == nodes(&after, TSCN_ENV_V19_BYTES));
    let grown = (TSCN_ENV_V19_BYTES - env) + (4 + 12) + (4 + 16);
    assert_eq!(after.len(), before.len() + grown);
}

#[test]
fn a_damaged_section_is_refused_and_reads_as_nothing_wrong() {
    let (blob, b) = baked(Target::Pc);
    let at = |table: &[u8]| table.as_ptr() as usize - blob.as_ptr() as usize;
    let (SceneEffects::Packed(e), SceneCameras::Packed(c)) = (b.effects(), b.cameras()) else {
        panic!("packed")
    };
    let (e, c) = (at(e), at(c));
    let broken = |f: &dyn Fn(&mut Vec<u8>)| {
        let mut v = blob.to_vec();
        f(&mut v);
        BakedScene::parse(v.leak()).unwrap()
    };
    let pointer = TSCN_HEADER + TSCN_ENV_V16_BYTES;
    let bad = [
        // A count past its bytes; a node past the scene's; two of one node; a
        // word that is neither yes nor no.
        broken(&|v| v[e - 4] = 200),
        broken(&|v| v[e] = 250),
        broken(&|v| {
            let first = v[e];
            v[e + 12] = first;
        }),
        broken(&|v| v[e + 8] = 7),
        // The first node past the scene's; a record with something in the bytes
        // that say nothing; a section of no records.
        broken(&|v| v[e + 24] = b.node_count() as u8),
        broken(&|v| v[e + 9] = 1),
        broken(&|v| v[e + 11] = 1),
        broken(&|v| {
            v[e - 4] = 0;
            v[pointer + 4..pointer + 8].copy_from_slice(&4u32.to_le_bytes());
        }),
        broken(&|v| v[c] = b.node_count() as u8),
        // A field of view that is no number, a near of nothing.
        broken(&|v| v[c + 4..c + 8].copy_from_slice(&f32::NAN.to_le_bytes())),
        broken(&|v| v[c + 8..c + 12].copy_from_slice(&0.0f32.to_le_bytes())),
        // Pointers that leave the blob, one for each.
        broken(&|v| v[pointer + 3] = 0x7f),
        broken(&|v| v[pointer + 15] = 0x7f),
    ];
    for (i, b) in bad.iter().enumerate() {
        assert_eq!(b.validate_tables(), Err(SceneError::BadTables), "{i}");
        assert_eq!(
            b.view().validate_tables(),
            Err(SceneError::BadTables),
            "{i}"
        );
        // Reading it all the same ends.
        assert!(b.effects().iter().count() <= 3 && b.cameras().iter().count() <= 1);
        let _ = (0..b.node_count())
            .filter_map(|n| b.effects().of(n))
            .count();
    }
    assert!(bad[0].effects().is_empty() && bad[11].effects().is_empty());
    assert!(bad[12].cameras().is_empty());
    // (The last node is one of the scene's.)
    let last = broken(&|v| v[e + 24] = b.node_count() as u8 - 1);
    last.validate_tables().unwrap();
}

#[test]
fn the_exported_code_names_them_and_only_where_there_are_any() {
    let (s, lib) = scene();
    let (code, warnings) = codegen::to_rust(&s, &lib);
    assert!(warnings.is_empty(), "{warnings:?}");
    let effects = code.split("pub static EFFECTS").nth(1).expect("EFFECTS");
    assert_eq!(effects.matches("trino_core::SceneEffect {").count(), 3);
    assert!(effects.contains("/* particles/steam */, playing: false }"));
    let cameras = code.split("pub static CAMERAS").nth(1).expect("CAMERAS");
    assert_eq!(cameras.matches("trino_core::SceneCamera {").count(), 1);
    assert!(cameras.contains("near: 0.25"), "{cameras}");
    // A scene without any has not a word of it.
    let mut bare = s.clone();
    bare.entities.truncate(1);
    let (code, _) = codegen::to_rust(&bare, &Library::default());
    assert!(!code.contains("EFFECTS") && !code.contains("CAMERAS"));
    // One that leaves them out on a platform names an empty table there.
    let text = r#"(version: 15, name: "l", entities: [
        (name: "a"),
        (name: "b", particles: Some((effect: "particles/fire")),
            platforms: (n64: Some((disabled: true)))),
    ])"#;
    let s = Scene::from_ron(text).unwrap();
    let (code, _) = codegen::to_rust_for(&s, &Library::default(), Target::N64);
    let table = code.split("pub static EFFECTS").nth(1).expect("EFFECTS");
    assert!(table.contains("List(&[") && !table.contains("SceneEffect {"));
    assert!(!code.contains("CAMERAS"));
    let items = |t| {
        let r = resolve_for(&s, &Library::default(), 0.0, t);
        r.items.iter().filter(|i| i.particles.is_some()).count()
    };
    assert_eq!((items(Target::Pc), items(Target::N64)), (1, 0));
}

/// A game names `EFFECTS` and `CAMERAS` whatever it is built for: a scene that
/// has one anywhere, in a prefab or on a console's bigger tier alone, writes
/// the table for every platform.
#[test]
fn a_table_that_is_empty_here_is_written_all_the_same() {
    let (_, mut lib) = scene();
    let mut root = Entity::new("Mast");
    root.camera = Some(CameraComponent::default());
    lib.prefabs
        .insert("prefabs/mast".into(), Prefab::new(root.clone()));
    let tables = |text: &str, target| {
        let s = Scene::from_ron(text).unwrap();
        let (code, _) = codegen::to_rust_for(&s, &lib, target);
        let records = |name: &str, record: &str| {
            let table = code.split(&format!("pub static {name}")).nth(1)?;
            let table = table.split("]);").next().unwrap();
            Some(table.matches(record).count())
        };
        (
            records("EFFECTS", "SceneEffect {"),
            records("CAMERAS", "SceneCamera {"),
        )
    };
    // Only the prefab has it, and this platform has not the instance.
    let part = r#"(version: 15, name: "p", entities: [
        (name: "a"),
        (name: "b", prefab: Some((path: "prefabs/PREFAB")),
            platforms: (n64: Some((disabled: true)))),
    ])"#;
    let brazier = part.replace("PREFAB", "brazier");
    assert_eq!(tables(&brazier, Target::Pc), (Some(1), None));
    assert_eq!(tables(&brazier, Target::N64), (Some(0), None));
    let mast = part.replace("PREFAB", "mast");
    assert_eq!(tables(&mast, Target::Pc), (None, Some(1)));
    assert_eq!(tables(&mast, Target::N64), (None, Some(0)));
    // Only a tier has it.
    for (tier, key) in [
        (Target::N64Expanded, "n64_expanded"),
        (Target::N3dsNew, "n3ds_new"),
    ] {
        let text = format!(
            r#"(version: 15, name: "t", entities: [
                (name: "a"),
                (name: "b", visible: false, particles: Some((effect: "particles/fire")),
                    camera: Some(()), platforms: ({key}: Some((visible: Some(true))))),
            ])"#
        );
        for t in Target::EVERY {
            let n = Some((t == tier) as usize);
            assert_eq!(tables(&text, t), (n, n), "{key} on {t:?}");
        }
    }
    // Nowhere: not a word.
    let hidden = r#"(version: 15, name: "h", entities: [
        (name: "a"),
        (name: "b", visible: false, particles: Some((effect: "particles/fire"))),
    ])"#;
    assert_eq!(tables(hidden, Target::Pc), (None, None));
}

/// What every node gained with painted masks (issue #372): compiled out on the
/// consoles, `None` where a baked scene names the mask.
const MASK_LINES: &str = "        #[cfg(not(any(target_os = \"none\", target_os = \"horizon\")))]\n        mask: None,\n";

/// A scene with each, baked and exported for each platform, to the byte: a
/// spark the N64 goes without and a camera that is the 3DS's own.
/// (`TRINO_BLESS=1` writes the files.)
#[test]
fn every_platforms_bake_is_the_golden() {
    let (mut s, lib) = scene();
    let own = r#"(version: 15, name: "own", entities: [
        (name: "sparks", particles: Some((effect: "particles/sparks")),
            platforms: (n64: Some((disabled: true)))),
        (name: "close", camera: Some((fov: 35.0, far: Some(12.0))),
            platforms: (pc: Some((disabled: true)), n64: Some((disabled: true)))),
    ])"#;
    s.entities.extend(Scene::from_ron(own).unwrap().entities);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let bless = std::env::var("TRINO_BLESS").is_ok();
    let mut stale = Vec::new();
    for (key, target, effects, cameras) in [
        ("pc", Target::Pc, 4, 1),
        ("web", Target::Web, 4, 1),
        ("n64", Target::N64, 3, 1),
        ("n3ds", Target::N3ds, 4, 2),
    ] {
        let (blob, warnings) = bake::to_tscn_for(&s, &lib, target);
        assert!(warnings.is_empty(), "{key}: {warnings:?}");
        let (code, _) = codegen::to_rust_for(&s, &lib, target);
        // (The goldens are the text without the painted masks' field.)
        let code = code.replace(MASK_LINES, "");
        let b = BakedScene::parse(blob.clone().leak()).unwrap();
        assert_eq!(
            (b.effects().len(), b.cameras().len()),
            (effects, cameras),
            "{key}"
        );
        let mut files = vec![
            (format!("carried_{key}.rs.txt"), code.into_bytes()),
            (format!("carried_{key}.tscn"), blob),
        ];
        // What the fuzzer starts from has a v19 blob too.
        if target == Target::N3ds {
            let seed = "../../../../fuzz/seeds/tscn/carried_v19";
            files.push((seed.to_string(), files[1].1.clone()));
        }
        for (file, now) in files {
            let path = dir.join(&file);
            if bless {
                std::fs::write(&path, &now).unwrap();
            } else if std::fs::read(&path).ok() != Some(now) {
                stale.push(file);
            }
        }
    }
    assert!(stale.is_empty(), "not the goldens: {stale:?}");
}

/// A camera leaves out the models wholly past its `far`, by the box each one
/// has in the world.
#[test]
fn a_camera_shows_what_it_reaches() {
    let text = r#"(version: 15, name: "s", entities: [
        (name: "eye", transform: (pos: (0.0, 1.0, 0.0), rot: (0.0, 90.0, 0.0), scale: (1.0, 1.0, 1.0)),
            camera: Some((far: Some(10.0)))),
        (name: "near", transform: (pos: (9.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            model: Some((path: "models/box"))),
        (name: "border", transform: (pos: (11.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            model: Some((path: "models/box"))),
        (name: "past", transform: (pos: (13.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            model: Some((path: "models/box"))),
        // A cube of 32 made a tile of 2, as tall as it was: 16 up and down.
        (name: "flat", transform: (pos: (13.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (0.0625, 0.0, 0.0625)),
            model: Some((path: "models/slab"))),
        (name: "sound", transform: (pos: (10.5, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0))),
        (name: "behind", transform: (pos: (-50.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            model: Some((path: "models/box"))),
    ])"#;
    let mut lib = Library::default();
    let cube = |half: f32| ([-half; 3], [half; 3]);
    lib.model_bounds.insert("models/box".into(), cube(1.0));
    lib.model_bounds.insert("models/slab".into(), cube(16.0));
    let r = resolve(&Scene::from_ron(text).unwrap(), &lib, 0.0);
    assert!(r.camera("roof").is_err() && r.cameras().count() == 1);
    let (from, view) = r.camera("eye").unwrap();
    let shown = |view| {
        let items = r.items.iter();
        let seen = items.filter(|i| i.shown_by(from, view, &lib.model_bounds));
        seen.map(|i| i.name.as_str()).collect::<Vec<_>>()
    };
    // (What stands behind the eye is the frustum's business.)
    assert_eq!(shown(&view), ["eye", "near", "border", "behind"]);
    let endless = trino_core::SceneCamera { far: 0.0, ..view };
    assert_eq!(shown(&endless).len(), 7);
}

/// A camera by its name path or the end of it; one that could be two is
/// neither, and the words say which there are.
#[test]
fn a_camera_is_found_by_its_name_or_not_at_all() {
    let resolved = |entities: &str| {
        let text = format!(r#"(version: 15, name: "s", entities: [{entities}])"#);
        resolve(&Scene::from_ron(&text).unwrap(), &Library::default(), 0.0)
    };
    let under = |parent: &str, x: f32| {
        format!(
            r#"(name: "{parent}", transform: (pos: ({x}, 0.0, 0.0), rot: (0.0, 0.0, 0.0),
                scale: (1.0, 1.0, 1.0)), children: [(name: "eye", camera: Some(()))]),"#
        )
    };
    let two = under("north", 1.0) + &under("south", 2.0);
    let r = resolved(&two);
    let x = |r: &trino_scene::Resolved, name: &str| -> Result<f32, String> {
        let (item, _) = r.camera(name)?;
        Ok(item.matrix.m[0][3])
    };
    assert_eq!(x(&r, "south/eye"), Ok(2.0));
    let said = x(&r, "eye").unwrap_err();
    assert!(said.contains("the end of north/eye, south/eye"), "{said}");
    let said = x(&r, "ye").unwrap_err();
    assert!(said.contains("cameras are north/eye, south/eye"), "{said}");
    // A whole name is that one, though others end in it, before it or after.
    let own = r#"(name: "eye", camera: Some(())),"#;
    for all in [two.clone() + own, own.to_string() + &two] {
        assert_eq!(x(&resolved(&all), "eye"), Ok(0.0));
    }
    // Nothing tells two siblings of one name apart.
    let twins = resolved(&(own.repeat(2) + &under("north", 1.0)));
    let said = x(&twins, "eye").unwrap_err();
    assert_eq!(said, "2 cameras are named eye: give each a name of its own");
    let twins = resolved(&under("north", 1.0).repeat(2));
    let said = x(&twins, "eye").unwrap_err();
    assert!(said.contains("2 cameras are named north/eye"), "{said}");
    let said = x(&resolved(r#"(name: "a")"#), "a").unwrap_err();
    assert_eq!(said, "the scene has no camera on an entity");
}
