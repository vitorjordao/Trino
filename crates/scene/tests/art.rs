//! The environment epic's fields (issue #381, scene v18, prefab v15): read,
//! written back, versioned, resolved into `DrawItem::art` and checked.

use trino_scene::art::{
    self, ArtItem, AutoLod, DecalDef, LodChain, LoosenDef, MergeDef, ProxyDef, RunGround,
};
use trino_scene::{
    Entity, Library, MaterialDef, Prefab, SCENE_BASE_VERSION, SCENE_VERSION, Scene, Target,
    resolve_for, resolve_part,
};

const STREET: &str = r#"(version: 18, name: "street", entities: [
    (name: "house", static: true, proxy: At(60.0), children: [
        (name: "wall", merge: Never, model: Some((path: "models/wall", lod: Auto)),
         paint: Some("paint/street/house.wall"),
         auto_masks: [Ground(height: 0.6), Occlusion(distance: 1.0), Wet(below: 0.3, channel: Wet),
                      Moss(up: 0.7, north: 0.5, strength: 0.5)],
         kit: Some((kit: "kits/old_town", part: "wall_door")),
         loosen: Some((seed: 7, turn: 2.0, offset: 0.03, scale: 0.02)),
         platforms: (n64: Some((masks: Some(false), merge: Some(Always))))),
        (name: "door", model: Some((path: "models/door", lod: Auto(pixels: 1.5, cull: Some(120.0))))),
        (name: "leak",
         decal: Some((material: "materials/leak", size: (0.6, 1.8, 0.4), angle: 45.0, fade: 0.1,
                      order: 1, on: ["world"])),
         platforms: (n64: Some((decal: Some(Burn))), n3ds: Some((decal: Some(Off))),
                     web: Some((proxy: Some(false))))),
    ]),
    (name: "lawn", static: true, foliage: Some((rules: "foliage/lawn",
        area: Box((12.0, 2.0, 8.0)), density: 0.5, seed: None)),
     platforms: (n64: Some((foliage: Some(0.0))), n3ds: Some((foliage: Some(0.5))))),
    (name: "wall_run", ground: Some("ground/valley"),
     props: Some((kind: "line", fields: [(key: "points", value: Vec3s([(0.0, 0.0, 0.0), (4.0, 0.0, 0.0)]))])),
     run: Some((kit: "kits/old_town", name: "retaining_wall", points: "points", seed: 3,
                ground: Step))),
    (name: "keep", static: false, children: [
        (name: "cart", model: Some((path: "models/cart"))),
    ]),
])"#;

fn library() -> Library {
    let mut lib = Library::default();
    lib.materials
        .insert("materials/leak".into(), MaterialDef::default());
    lib
}

fn street() -> Scene {
    Scene::from_ron(STREET).expect("the street parses")
}

#[test]
fn every_field_reads_and_writes_back() {
    let scene = street();
    let house = &scene.entities[0];
    assert_eq!(house.fixed, Some(true));
    assert_eq!(house.proxy, Some(ProxyDef::At(60.0)));
    let wall = &house.children[0];
    assert_eq!(wall.merge, Some(MergeDef::Never));
    assert_eq!(wall.auto_masks.len(), 4);
    assert_eq!(
        wall.loosen,
        Some(LoosenDef {
            seed: 7,
            turn: 2.0,
            offset: 0.03,
            scale: 0.02
        })
    );
    let lod = |i: usize| house.children[i].model.as_ref().unwrap().lod.clone();
    assert_eq!(lod(0), LodChain::Auto(AutoLod::default()));
    assert_eq!(
        lod(1),
        LodChain::Auto(AutoLod {
            pixels: 1.5,
            cull: Some(120.0),
            impostor: None
        })
    );
    let run = scene.entities[2].run.as_ref().unwrap();
    assert_eq!(run.ground, RunGround::Step);

    let text = scene.to_ron();
    for written in [
        "static: true",
        "static: false",
        "merge: Never",
        "proxy: At(60.0)",
        "lod: Auto,",
        "lod: Auto(",
        "cull: Some(120.0)",
        "loosen: Some((",
        "seed: 7",
        "ground: Step",
    ] {
        assert!(text.contains(written), "{written} in:\n{text}");
    }
    assert_eq!(Scene::from_ron(&text).expect("its own text"), scene);
}

#[test]
fn a_loosen_alone_reads_writes_and_counts() {
    let text = r#"(version: 11, name: "s", entities: [(name: "a",
        loosen: Some((seed: 7, turn: 2.0, offset: 0.03, scale: 0.02)))])"#;
    let scene = Scene::from_ron(text).unwrap();
    assert!(art::uses(&scene.entities[0]));
    assert_eq!(scene.file_version(), 18);
    assert_eq!(Scene::from_ron(&scene.to_ron()).unwrap(), scene);
    let missing =
        Scene::from_ron(r#"(version: 18, name: "s", entities: [(name: "a", loosen: Some(()))])"#)
            .unwrap();
    assert_eq!(
        missing.entities[0].loosen,
        Some(LoosenDef {
            seed: 0,
            turn: 0.0,
            offset: 0.0,
            scale: 0.0
        })
    );
    let unknown = r#"(version: 18, name: "s", entities: [(name: "a", loosen: Some((tilt: 1.0)))])"#;
    assert!(Scene::from_ron(unknown).unwrap_err().contains("tilt"));
}

#[test]
fn a_file_is_written_with_the_lowest_version_that_holds_it() {
    assert_eq!(SCENE_VERSION, 18);
    assert_eq!(street().file_version(), 18);
    // Without the fields, the version it had: also when read as a v18 file.
    for version in [17, 18] {
        let plain = Scene::from_ron(&format!(
            r#"(version: {version}, name: "p", entities: [(name: "a",
               model: Some((path: "models/a", lod: [(path: None, distance: 5.0)])))])"#
        ))
        .unwrap();
        assert_eq!(plain.file_version(), SCENE_BASE_VERSION);
        assert!(plain.to_ron().contains("lod: ["), "{}", plain.to_ron());
    }
    // Each field alone raises it.
    for field in [
        "static: true",
        "merge: Auto",
        "proxy: Auto",
        "paint: Some(\"paint/a\")",
        "auto_masks: [Ground(height: 1.0)]",
        "ground: Some(\"ground/a\")",
        "model: Some((path: \"models/a\", lod: Auto))",
        "platforms: (n64: Some((merge: Some(Never))))",
        "children: [(name: \"b\", static: false)]",
        "prefab: Some((path: \"prefabs/p\", overrides: [(target: \"\", static: false)]))",
    ] {
        let s = Scene::from_ron(&format!(
            r#"(version: 11, name: "s", entities: [(name: "a", {field})])"#
        ))
        .unwrap_or_else(|e| panic!("{field}: {e}"));
        assert_eq!(s.file_version(), 18, "{field}");
        assert_eq!(Scene::from_ron(&s.to_ron()).unwrap(), s, "{field}");
    }
}

#[test]
fn a_prefab_counts_what_its_own_file_writes() {
    let read = |text: &str| Prefab::from_ron(text).unwrap_or_else(|e| panic!("{e}"));
    let uses = read(r#"(version: 14, root: (name: "p", static: true))"#);
    assert_eq!(uses.file_version(), 15);
    assert_eq!(read(&uses.to_ron()), uses);
    let plain = read(r#"(version: 15, root: (name: "p"))"#);
    assert_eq!(
        plain.file_version(),
        trino_scene::prefab::PREFAB_BASE_VERSION
    );
    // A variant: of its overrides, not of the base's tree.
    let variant = read(
        r#"(version: 14, base: (path: "prefabs/p", overrides: [(target: "", merge: Never)]))"#,
    );
    assert_eq!(variant.file_version(), 15);
    assert_eq!(read(&variant.to_ron()), variant);
    let quiet = read(r#"(version: 14, base: (path: "prefabs/p"))"#);
    assert_eq!(quiet.file_version(), 14);
}

#[test]
fn a_wrong_lod_says_what_is_wrong() {
    let lod = |lod: &str| {
        Scene::from_ron(&format!(
            r#"(version: 18, name: "s", entities: [(name: "a",
               model: Some((path: "models/a", lod: {lod})))])"#
        ))
    };
    for (text, named) in [
        ("[(path: None)]", "distance"),
        ("Atuo", "Atuo"),
        ("Auto(pixel: 2.0)", "pixel"),
    ] {
        let e = lod(text).expect_err(text);
        assert!(e.contains(named) && e.contains("lod"), "{text}: {e}");
    }
    // A file that turns an extension on keeps working inside the list.
    let file = r#"#![enable(implicit_some)]
        (version: 12, name: "s", entities: [(name: "a",
            model: (path: "models/a", lod: [(path: "models/b", distance: 5.0)]))])"#;
    let s = Scene::from_ron(file).unwrap();
    let m = s.entities[0].model.as_ref().unwrap();
    assert_eq!(m.lod[0].path.as_deref(), Some("models/b"));
}

fn art<'a>(r: &'a trino_scene::Resolved, name: &str) -> Option<&'a ArtItem> {
    let item = r.items.iter().find(|i| i.name == name);
    item.unwrap_or_else(|| panic!("{name}")).art.as_deref()
}

#[test]
fn an_item_has_what_it_inherits_and_what_its_platform_says() {
    let (scene, lib) = (street(), library());
    let on = |t| resolve_for(&scene, &lib, 0.0, t);
    let pc = on(Target::Pc);
    // The run names a kit this library has not: said, and nothing is drawn
    // for it (issue #370).
    assert_eq!(pc.warnings, ["wall_run: unknown kit `kits/old_town`"]);

    let root = pc.items.iter().position(|i| i.name == "house").unwrap() as u32;
    let house = art(&pc, "house").unwrap();
    assert_eq!(house.proxy, Some(ProxyDef::At(60.0)));
    let wall = art(&pc, "house/wall").unwrap();
    assert!(wall.fixed);
    assert_eq!((wall.merge, wall.proxy_root), (MergeDef::Never, Some(root)));
    assert_eq!(wall.proxy, None);
    assert_eq!(wall.paint.as_deref(), Some("paint/street/house.wall"));
    assert_eq!(wall.auto_masks.len(), 4);
    assert_eq!(wall.kit.as_ref().unwrap().part, "wall_door");
    // `static: false` takes the subtree out, and then nothing is said.
    assert_eq!(art(&pc, "keep/cart"), None);
    assert_eq!(
        art(&pc, "lawn").unwrap().foliage.as_ref().unwrap().density,
        0.5
    );

    let n64 = on(Target::N64);
    let wall = art(&n64, "house/wall").unwrap();
    assert_eq!(wall.merge, MergeDef::Always);
    assert_eq!((wall.paint.as_deref(), wall.auto_masks.len()), (None, 0));
    let leak = art(&n64, "house/leak").unwrap();
    assert!(leak.burn && leak.decal.is_some());
    assert!(art(&n64, "lawn").unwrap().foliage.is_none());
    // The expanded console follows its console.
    assert!(art(&on(Target::N64Expanded), "house/leak").unwrap().burn);

    let n3ds = on(Target::N3ds);
    assert_eq!(art(&n3ds, "house/leak").unwrap().decal, None);
    assert_eq!(
        art(&n3ds, "lawn")
            .unwrap()
            .foliage
            .as_ref()
            .unwrap()
            .density,
        0.25
    );
    assert_eq!(
        art(&pc, "house/leak").unwrap().decal,
        Some(DecalDef {
            material: "materials/leak".into(),
            size: [0.6, 1.8, 0.4],
            angle: 45.0,
            fade: 0.1,
            order: 1,
            on: vec!["world".into()],
            rect: None,
        })
    );
    // `proxy: false` is of the entity it is said on.
    assert!(art(&on(Target::Web), "house").unwrap().proxy.is_some());
}

#[test]
fn a_part_resolved_alone_is_the_part_of_the_whole() {
    let (mut scene, lib) = (street(), library());
    let mut out = resolve_for(&scene, &lib, 0.0, Target::N64);
    // A moved wall, under a static proxy: what it inherits must not be lost.
    for path in [vec![0usize, 0], vec![3, 0], vec![0], vec![1]] {
        scene.get_mut(&path).unwrap().transform.pos[0] += 1.0;
        if resolve_part(&mut out, &scene, &lib, 0.0, Target::N64, &path).is_none() {
            out = resolve_for(&scene, &lib, 0.0, Target::N64);
        }
        assert_eq!(out, resolve_for(&scene, &lib, 0.0, Target::N64), "{path:?}");
    }
}

#[test]
fn each_problem_names_the_entity() {
    let lib = library();
    let say = |entity: &str| {
        let s = Scene::from_ron(&format!(
            r#"(version: 18, name: "s", entities: [{entity}])"#
        ))
        .unwrap_or_else(|e| panic!("{entity}: {e}"));
        resolve_for(&s, &lib, 0.0, Target::Pc).warnings
    };
    for (entity, named) in [
        (
            r#"(name: "a", static: true, model: Some((path: "m", anim: Some((clip: "x")))))"#,
            "`anim`",
        ),
        (
            r#"(name: "a", static: true, anim_graph: Some((graph: "anim/a")))"#,
            "`anim_graph`",
        ),
        (
            r#"(name: "a", static: true, character: Some(()))"#,
            "`character`",
        ),
        (
            r#"(name: "a", static: true, props: Some((kind: "k")))"#,
            "`props`",
        ),
        (
            r#"(name: "a", static: true, platforms: (n64: Some((visible: Some(false)))))"#,
            "`platforms` with `visible`",
        ),
        (r#"(name: "a", proxy: Auto)"#, "not `static`"),
        (r#"(name: "a", static: true, proxy: At(0.0))"#, "distance"),
        (
            r#"(name: "a", decal: Some((material: "materials/none", size: (1.0, 1.0, 1.0))))"#,
            "unknown material",
        ),
        (
            r#"(name: "a", decal: Some((material: "materials/leak", size: (0.0, 1.0, 1.0))))"#,
            "size",
        ),
        (
            r#"(name: "a", decal: Some((material: "materials/leak", size: (1.0, 1.0, 1.0), angle: 91.0)))"#,
            "angle",
        ),
        (
            r#"(name: "a", model: Some((path: "m")), decal: Some((material: "materials/leak", size: (1.0, 1.0, 1.0))))"#,
            "with a `model`",
        ),
        (r#"(name: "a", paint: Some("paint/a"))"#, "no `model`"),
        (
            r#"(name: "a", model: Some((path: "m")), paint: Some("art/a"))"#,
            "not under `paint/`",
        ),
        (
            r#"(name: "a", model: Some((path: "m")), paint: Some("paint/a.tpnt"))"#,
            ".tpnt",
        ),
        (
            r#"(name: "a", auto_masks: [Moss(up: 2.0, north: 0.0)])"#,
            "Moss up",
        ),
        (
            r#"(name: "a", run: Some((kit: "kits/a", name: "w")))"#,
            "has not",
        ),
        (
            r#"(name: "a", props: Some((kind: "k", fields: [(key: "points", value: F32(1.0))])), run: Some((kit: "kits/a", name: "w")))"#,
            "not Vec3s",
        ),
        (
            r#"(name: "a", loosen: Some((turn: -1.0)))"#,
            "`loosen` turn",
        ),
        (
            r#"(name: "a", loosen: Some((offset: inf)))"#,
            "`loosen` offset",
        ),
        (
            r#"(name: "a", loosen: Some((scale: NaN)))"#,
            "`loosen` scale",
        ),
        (
            r#"(name: "a", model: Some((path: "m", lod: Auto(pixels: 0.0))))"#,
            "pixels",
        ),
        (
            r#"(name: "a", platforms: (n64: Some((foliage: Some(-1.0)))))"#,
            "foliage",
        ),
    ] {
        let said = say(entity);
        let hit = said.iter().find(|w| w.contains(named));
        let hit = hit.unwrap_or_else(|| panic!("{named}: {said:?}"));
        assert!(hit.starts_with("a: "), "{hit}");
    }
    // What hangs on the ancestors.
    let said = say(r#"(name: "up", static: true, children: [
        (name: "in", character: Some(())),
        (name: "p", proxy: Auto, children: [(name: "q", proxy: Auto)])])"#);
    assert!(
        said.iter()
            .any(|w| w.starts_with("up/in: ") && w.contains("inherited")),
        "{said:?}"
    );
    assert!(
        said.iter()
            .any(|w| w.starts_with("up/p/q: ") && w.contains("inside another")),
        "{said:?}"
    );
    let said = say(
        r#"(name: "room", vis: Some(Cell(size: (4.0, 4.0, 4.0))), children: [
        (name: "moss", foliage: Some((rules: "foliage/a", area: Box((1.0, 1.0, 1.0)))))])"#,
    );
    assert!(said.iter().any(|w| w.contains("interior cell")), "{said:?}");
}

#[test]
fn a_lod_list_may_follow_a_comment() {
    let scene = Scene::from_ron(
        r#"(version: 18, name: "s", entities: [
            (name: "a", model: Some((path: "m", lod: // the far one
                /* and only it */
                [(distance: 10.0, path: Some("models/far"))]))),
        ])"#,
    )
    .unwrap();
    assert_eq!(scene.entities[0].model.as_ref().unwrap().lod.len(), 1);
}

#[test]
fn a_lod_error_is_at_the_files_line() {
    let e = Scene::from_ron(
        r#"(version: 18, name: "s", entities: [
            (name: "a", model: Some((path: "m",
                lod: [(distanse: 10.0)]))),
        ])"#,
    )
    .unwrap_err();
    assert!(e.contains("3:"), "{e}");
    assert!(!e.contains("lod: 1:"), "{e}");
}

#[test]
fn a_lod_error_is_at_the_bad_levels_line() {
    // (Not at the end of the list, four lines further down.)
    let e = Scene::from_ron(
        r#"(version: 18, name: "s", entities: [
            (name: "a", model: Some((path: "m", lod: [
                (distance: 10.0),
                (distanse: 20.0),
                (distance: 30.0),
                (distance: 40.0),
            ]))),
        ])"#,
    )
    .unwrap_err();
    assert!(e.contains(" 4:"), "{e}");
    assert!(!e.contains("lines-up"), "{e}");
}

#[test]
fn a_runs_points_do_not_keep_it_from_being_static() {
    let lib = library();
    let say = |entities: &str| {
        let s = Scene::from_ron(&format!(
            r#"(version: 18, name: "s", entities: [{entities}])"#
        ))
        .unwrap_or_else(|e| panic!("{entities}: {e}"));
        resolve_for(&s, &lib, 0.0, Target::Pc).warnings
    };
    let run = r#"run: Some((kit: "kits/a", name: "w")),
        props: Some((kind: "line", fields: [(key: "points", value: Vec3s([(0.0, 0.0, 0.0)]))]))"#;
    for entities in [
        format!(r#"(name: "a", static: true, {run})"#),
        format!(r#"(name: "street", static: true, children: [(name: "a", {run})])"#),
    ] {
        let said = say(&entities);
        assert!(!said.iter().any(|w| w.contains("`static`")), "{said:?}");
    }
    // Its other blocks are still the game's.
    let said = say(
        r#"(name: "a", static: true, run: Some((kit: "kits/a", name: "w")), blocks: [
            (kind: "line", fields: [(key: "points", value: Vec3s([(0.0, 0.0, 0.0)]))]),
            (kind: "door"),
        ])"#,
    );
    assert!(
        said.iter().any(|w| w.contains("`static` with `props`")),
        "{said:?}"
    );
}

#[test]
fn a_proxy_root_resolved_alone_keeps_its_place_in_the_scene() {
    let mut scene = Scene::from_ron(
        r#"(version: 18, name: "s", entities: [
            (name: "a"),
            (name: "p", static: true, proxy: Auto),
        ])"#,
    )
    .unwrap();
    let lib = library();
    let mut out = resolve_for(&scene, &lib, 0.0, Target::Pc);
    scene.get_mut(&[1]).unwrap().transform.pos[0] += 1.0;
    assert!(resolve_part(&mut out, &scene, &lib, 0.0, Target::Pc, &[1]).is_some());
    assert_eq!(out, resolve_for(&scene, &lib, 0.0, Target::Pc));
}

/// A `paint:` line is where the brush and `xtask` write: one that leaves the
/// project is refused as the file is read, for a mask, a lawn and an
/// instance's part alike.
#[test]
fn a_paint_line_may_not_leave_the_project() {
    let scene = |entity: &str| format!("(version: 18, name: \"s\", entities: [{entity}])");
    for path in ["paint/../../other/a", "paint/s/..", "paint\\\\..\\\\a"] {
        for entity in [
            format!(r#"(name: "a", model: Some((path: "m")), paint: Some("{path}"))"#),
            format!(
                r#"(name: "a", foliage: Some((rules: "foliage/x", area: Box((1.0, 1.0, 1.0)),
                    paint: Some("{path}"))))"#
            ),
            format!(
                r#"(name: "a", prefab: Some((path: "prefabs/p", overrides: [
                    (target: "x", paint: Some("{path}"))])))"#
            ),
        ] {
            let e = Scene::from_ron(&scene(&entity)).expect_err(&entity);
            assert!(e.contains("may not leave the project"), "{entity}: {e}");
        }
    }
    let good = r#"(name: "a", model: Some((path: "m")), paint: Some("paint/s/a..b"))"#;
    assert!(Scene::from_ron(&scene(good)).is_ok());
}

/// A `paint:` line goes where the scene writes the item, and the scene then
/// draws it painted: on the entity, or as the override of a prefab's part by
/// its name below the prefab's root. A name that is not under the entity, or a
/// part of another prefab inside it, is refused and nothing is written
/// (issue #372).
#[test]
fn set_paint_names_the_part_the_scene_draws() {
    let model = || trino_scene::ModelComponent::new("models/a");
    let mut lib = Library::default();
    let inner = Entity::new("lamp").with_model(model());
    lib.prefabs
        .insert("prefabs/lamp".into(), trino_scene::Prefab::new(inner));
    let mut root = Entity::new("cottage").with_model(model());
    let mut shell = Entity::new("shell").with_model(model());
    shell.children.push(Entity::new("door").with_model(model()));
    let mut nested = Entity::new("light");
    nested.prefab = Some(trino_scene::PrefabInstance::new("prefabs/lamp"));
    root.children.extend([shell, nested]);
    lib.prefabs
        .insert("prefabs/cottage".into(), trino_scene::Prefab::new(root));

    let mut scene = Scene::new("t");
    // (Named as the prefab's root, and not.)
    for name in ["cottage", "house"] {
        let mut e = Entity::new(name);
        e.prefab = Some(trino_scene::PrefabInstance::new("prefabs/cottage"));
        scene.entities.push(e);
    }
    let painted = |scene: &Scene, item: &str| {
        let resolved = trino_scene::resolve(scene, &lib, 0.0);
        assert_eq!(resolved.warnings, Vec::<String>::new(), "{item}");
        let of = resolved.items.iter().find(|i| i.name == item).unwrap();
        of.art.as_ref().and_then(|a| a.paint.clone())
    };
    for (i, own) in ["cottage", "house"].into_iter().enumerate() {
        for part in ["cottage", "cottage/shell", "cottage/shell/door"] {
            let item = format!("{own}/{part}");
            let path = format!("paint/t/{i}-{}", part.replace('/', "-"));
            assert_eq!(painted(&scene, &item), None, "{item}");
            scene.entities[i]
                .set_paint(own, &item, &path, &lib)
                .unwrap();
            assert_eq!(painted(&scene, &item), Some(path), "{item}");
        }
        let before = scene.clone();
        for other in ["other/shell", "cottages", "house-2"] {
            let e = scene.entities[i].set_paint(own, other, "paint/t/x", &lib);
            assert!(e.unwrap_err().contains("is no part of"), "{other}");
        }
        for (gone, says) in [
            ("cottage/light/lamp", "in the prefab that writes it"),
            ("cottage/roof", "is not a part `prefabs/cottage` writes"),
        ] {
            let item = format!("{own}/{gone}");
            let e = scene.entities[i].set_paint(own, &item, "paint/t/x", &lib);
            assert!(e.unwrap_err().contains(says), "{item}");
        }
        assert!(scene == before);
    }
    // An entity of the scene's own.
    let mut plain = Entity::new("rock").with_model(model());
    plain
        .set_paint("rock", "rock", "paint/t/rock", &lib)
        .unwrap();
    assert_eq!(plain.paint.as_deref(), Some("paint/t/rock"));
    assert!(
        plain
            .set_paint("rock", "rock/moss", "paint/t/x", &lib)
            .is_err()
    );
}
