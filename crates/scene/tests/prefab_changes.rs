//! What an instance changes in its prefab, one thing at a time (issue #334,
//! ADR 0103): every kind of change is written, read, baked on every platform,
//! listed, taken back and given to the prefab; variants; an instance in the
//! place of an entity.
//!
//! The oracle of a change is the prefab with that change made in it by hand:
//! the two scenes have to bake, and export, the same bytes.

use trino_scene::{
    BlockOverride, Changed, ColliderComponent, Entity, Library, LightComponent, MaterialDef,
    ModelComponent, Opened, Override, Prefab, PrefabInstance, PropField, PropValue, PropsComponent,
    Scene, ShadowComponent, ShapeDef, Swap, Target, Transform, TransformOverride, bake, codegen,
    prefab_as_scene, resolve,
};

fn field(key: &str, value: PropValue) -> PropField {
    PropField {
        key: key.into(),
        value,
    }
}

fn block(kind: &str, fields: Vec<PropField>) -> PropsComponent {
    PropsComponent {
        fields,
        ..PropsComponent::new(kind)
    }
}

/// post ─ arm ─ lamp
///      └ base
fn post() -> Entity {
    let mut arm = Entity::new("arm")
        .at([0.0, 2.0, 0.5])
        .with_model(ModelComponent::new("models/arm"));
    arm.shadow = Some(ShadowComponent::default());
    arm.collider = Some(ColliderComponent {
        shape: ShapeDef::Box {
            size: [1.0, 0.2, 0.2],
        },
        offset: [0.0; 3],
        trigger: false,
        layer: None,
        one_way: false,
    });
    arm.set_blocks(vec![
        block(
            "swing",
            vec![
                field("reach", PropValue::F32(2.0)),
                field("lamp", PropValue::Entity("./arm/lamp".into())),
            ],
        ),
        block("sound", vec![field("volume", PropValue::F32(0.5))]),
    ]);
    let mut lamp = Entity::new("lamp").with_model(ModelComponent::new("models/lamp"));
    lamp.light = Some(LightComponent::default());
    arm.children.push(lamp);
    let mut root = Entity::new("post").with_model(ModelComponent::new("models/post"));
    root.children = vec![
        arm,
        Entity::new("base").with_model(ModelComponent::new("models/base")),
    ];
    root
}

const POST: &str = "prefabs/post";

fn library() -> Library {
    let mut lib = Library::default();
    let rust = MaterialDef {
        tint: [150, 60, 20, 255],
        ..MaterialDef::default()
    };
    lib.materials.insert("materials/rust".into(), rust);
    lib.insert_prefab(POST, Prefab::new(post()));
    lib
}

fn of(target: &str) -> Override {
    Override {
        target: target.into(),
        ..Override::default()
    }
}

/// `a` with `overrides`, `b` as the prefab is, and something that names a
/// part of each.
fn scene(overrides: Vec<Override>) -> Scene {
    let mut s = Scene::new("s");
    let instance = |name: &str, overrides| Entity {
        prefab: Some(PrefabInstance {
            path: POST.into(),
            overrides,
        }),
        ..Entity::new(name)
    };
    let mut a = instance("a", overrides);
    a.transform.pos = [3.0, 0.0, 0.0];
    let mut guard = Entity::new("guard");
    guard.set_blocks(vec![block(
        "guard",
        vec![field("at", PropValue::Entity("b/post/arm".into()))],
    )]);
    s.entities = vec![a, instance("b", Vec::new()), guard];
    s
}

/// What every platform makes of the scene.
fn made(s: &Scene, lib: &Library) -> Vec<(Vec<u8>, String, Vec<String>)> {
    let all = Target::ALL.iter();
    all.map(|t| {
        let (blob, warnings) = bake::to_tscn_for(s, lib, *t);
        (blob, codegen::to_rust_for(s, lib, *t).0, warnings)
    })
    .collect()
}

/// The scene as `made`, of a prefab `edit` changed by hand, only for `a`.
fn by_hand(edit: impl FnOnce(&mut Entity)) -> Vec<(Vec<u8>, String, Vec<String>)> {
    let mut lib = library();
    let mut root = post();
    edit(&mut root);
    lib.insert_prefab("prefabs/hand", Prefab::new(root));
    let mut s = scene(Vec::new());
    s.entities[0].prefab = Some(PrefabInstance::new("prefabs/hand"));
    made(&s, &lib)
}

/// Edit an instance, or close one that was opened, where nothing is to be
/// said of it: whether anything changed.
fn change(lib: &Library, inst: &mut PrefabInstance, edited: &Entity) -> Result<bool, String> {
    let done = lib.edit_instance(inst, edited)?;
    assert_eq!(done.notes, [""; 0]);
    Ok(done.changed)
}

fn close(lib: &Library, s: &mut Scene, opened: &Opened) -> Result<bool, String> {
    let done = lib.close_instance(s, opened)?;
    assert_eq!(done.notes, [""; 0]);
    Ok(done.changed)
}

type Edit = fn(&mut Entity);

/// One change of every kind, and the same made by hand in the prefab.
fn kinds() -> Vec<(Changed, Override, Edit)> {
    fn arm(root: &mut Entity) -> &mut Entity {
        &mut root.children[0]
    }
    let model = ModelComponent {
        lod: Default::default(),
        ..ModelComponent::new("models/other")
    };
    let mut spot = LightComponent::spot();
    spot.radius = 9.0;
    let turned = {
        let mut t = Transform::default();
        t.set_rot([0.0, 33.0, 0.0]);
        t
    };
    let blade = Entity::new("blade")
        .at([0.0, 0.0, 1.0])
        .with_model(ModelComponent::new("models/blade"));
    let on_arm = |o: Override| Override {
        target: "arm".into(),
        ..o
    };
    let second = |b: BlockOverride| {
        on_arm(Override {
            blocks: vec![BlockOverride {
                kind: "sound".into(),
                ..b
            }],
            ..Override::default()
        })
    };
    vec![
        (
            Changed::Model,
            on_arm(Override {
                model: Some(Swap::Replace(model)),
                material: Some("materials/rust".into()),
                tint: Some([9, 8, 7, 255]),
                ..Override::default()
            }),
            |r| {
                arm(r).model = Some(ModelComponent {
                    material: Some("materials/rust".into()),
                    tint: Some([9, 8, 7, 255]),
                    ..ModelComponent::new("models/other")
                });
            },
        ),
        (
            Changed::Model,
            on_arm(Override {
                model: Some(Swap::Remove),
                ..Override::default()
            }),
            |r| arm(r).model = None,
        ),
        (
            Changed::Material,
            on_arm(Override {
                material: Some("materials/rust".into()),
                ..Override::default()
            }),
            |r| arm(r).model.as_mut().unwrap().material = Some("materials/rust".into()),
        ),
        (
            Changed::Tint,
            on_arm(Override {
                tint: Some([10, 20, 30, 255]),
                ..Override::default()
            }),
            |r| arm(r).model.as_mut().unwrap().tint = Some([10, 20, 30, 255]),
        ),
        (
            Changed::Visible,
            on_arm(Override {
                visible: Some(false),
                ..Override::default()
            }),
            |r| arm(r).visible = false,
        ),
        (
            Changed::Position,
            on_arm(Override {
                transform: TransformOverride {
                    pos: Some([1.0, 2.0, 3.0]),
                    ..TransformOverride::default()
                },
                ..Override::default()
            }),
            |r| arm(r).transform.pos = [1.0, 2.0, 3.0],
        ),
        (
            Changed::Rotation,
            on_arm(Override {
                transform: TransformOverride {
                    rot: Some(turned.rot),
                    quat: turned.quat,
                    ..TransformOverride::default()
                },
                ..Override::default()
            }),
            |r| arm(r).transform.set_rot([0.0, 33.0, 0.0]),
        ),
        (
            Changed::Scale,
            on_arm(Override {
                transform: TransformOverride {
                    scale: Some([2.0, 2.0, 2.0]),
                    ..TransformOverride::default()
                },
                ..Override::default()
            }),
            |r| arm(r).transform.scale = [2.0, 2.0, 2.0],
        ),
        (
            Changed::Shadow,
            on_arm(Override {
                shadow: Some(ShadowComponent {
                    radius: 4.0,
                    ..ShadowComponent::default()
                }),
                ..Override::default()
            }),
            |r| arm(r).shadow.as_mut().unwrap().radius = 4.0,
        ),
        (
            Changed::Collider,
            on_arm(Override {
                collider: Some(Swap::Remove),
                ..Override::default()
            }),
            |r| arm(r).collider = None,
        ),
        (
            Changed::Light,
            Override {
                light: Some(Swap::Replace(spot)),
                ..of("arm/lamp")
            },
            |r| {
                let mut spot = LightComponent::spot();
                spot.radius = 9.0;
                arm(r).children[0].light = Some(spot);
            },
        ),
        (
            Changed::Light,
            Override {
                light: Some(Swap::Remove),
                ..of("arm/lamp")
            },
            |r| arm(r).children[0].light = None,
        ),
        (
            Changed::Prop("reach".into()),
            on_arm(Override {
                props: vec![field("reach", PropValue::F32(7.0))],
                ..Override::default()
            }),
            |r| arm(r).blocks_mut().next().unwrap().fields[0].value = PropValue::F32(7.0),
        ),
        (
            Changed::Enabled {
                kind: "sound".into(),
                nth: 0,
            },
            second(BlockOverride {
                enabled: Some(false),
                ..BlockOverride::default()
            }),
            |r| arm(r).blocks_mut().nth(1).unwrap().enabled = false,
        ),
        (
            Changed::Field {
                kind: "sound".into(),
                nth: 0,
                key: "volume".into(),
            },
            second(BlockOverride {
                fields: vec![field("volume", PropValue::F32(1.0))],
                ..BlockOverride::default()
            }),
            |r| arm(r).blocks_mut().nth(1).unwrap().fields[0].value = PropValue::F32(1.0),
        ),
        (
            Changed::Removed,
            Override {
                removed: true,
                ..of("base")
            },
            |r| drop(r.children.remove(1)),
        ),
        (
            Changed::Added {
                nth: 0,
                name: "blade".into(),
            },
            on_arm(Override {
                added: vec![blade],
                ..Override::default()
            }),
            |r| {
                let blade = ModelComponent::new("models/blade");
                let blade = Entity::new("blade").at([0.0, 0.0, 1.0]).with_model(blade);
                arm(r).children.push(blade);
            },
        ),
    ]
}

#[test]
fn each_kind_is_written_read_and_baked_on_every_platform() {
    let lib = library();
    let plain = made(&scene(Vec::new()), &lib);
    for (what, o, by) in kinds() {
        let s = scene(vec![o]);
        let text = s.to_ron();
        assert_eq!(Scene::from_ron(&text).unwrap(), s, "{what}: {text}");
        assert_eq!(s.to_ron_over(&text), text, "{what}");
        let now = made(&s, &lib);
        assert!(now != plain, "{what}: the bakes do not show it");
        for ((now, hand), t) in now.iter().zip(&by_hand(by)).zip(Target::ALL) {
            assert_eq!(now.2, hand.2, "{what}, {t:?}");
            assert!(now.0 == hand.0, "{what}, {t:?}: other bytes");
            assert_eq!(now.1, hand.1, "{what}, {t:?}");
        }
        let changes = s.entities[0].prefab.as_ref().unwrap().changes();
        let whats: Vec<_> = changes.iter().map(|c| c.what.clone()).collect();
        assert_eq!(whats, [what]);
    }
}

/// `Changed` names every field an override has: with all of them at once,
/// taking each out leaves nothing.
#[test]
fn taken_one_by_one_nothing_is_left() {
    let (mut whole, mut all) = (Vec::new(), Vec::new());
    for (what, o, _) in kinds() {
        if !all.contains(&what) {
            all.push(what);
            whole.push(o);
        }
    }
    let mut i = PrefabInstance {
        path: POST.into(),
        overrides: whole,
    };
    // (The model's own material and tint are part of it, not changes.)
    assert_eq!(i.changes().len(), all.len());
    while let Some(c) = i.changes().first().cloned() {
        let left = i.changes().len();
        let taken = i.take(&c).unwrap();
        assert_eq!(taken.changes().len(), 1, "{c}");
        assert_eq!(i.changes().len(), left - 1, "{c}");
    }
    assert!(i.overrides.is_empty());
}

#[test]
fn only_a_file_that_uses_them_has_the_new_version() {
    use Changed as C;
    for (what, o, _) in kinds() {
        let new = matches!(what, C::Model | C::Light | C::Removed | C::Added { .. });
        let s = scene(vec![o.clone()]);
        assert_eq!(s.file_version() == 16, new, "{what}: {}", s.file_version());
        let mut p = Entity::new("yard");
        p.children = s.entities;
        assert_eq!(Prefab::new(p).file_version() == 14, new, "{what}");
    }
    assert_eq!(
        Prefab::variant(PrefabInstance::new(POST)).file_version(),
        14
    );
    // The file before, which has none of it, opens and is saved as it was.
    let old = "(version: 13, root: (name: \"r\", camera: Some(())))";
    assert_eq!(Prefab::from_ron(old).unwrap().to_ron_over(old), old);
}

#[test]
fn what_is_gone_is_said() {
    let said = |o: Override| resolve(&scene(vec![o]), &library(), 0.0).warnings;
    for stale in [
        Override {
            removed: true,
            ..of("leg")
        },
        Override {
            added: vec![Entity::new("x")],
            ..of("arm/hand")
        },
        Override {
            light: Some(Swap::Remove),
            ..of("leg")
        },
    ] {
        let name = stale.target.clone();
        let said = said(stale);
        assert!(said[0].contains(&format!("`{name}` not found")), "{said:?}");
    }
    let nothing = [
        (
            "its light",
            Override {
                light: Some(Swap::Remove),
                ..of("arm")
            },
        ),
        (
            "its model",
            Override {
                model: Some(Swap::Remove),
                ..of("mast")
            },
        ),
        (
            "the prefab's root",
            Override {
                removed: true,
                ..of("")
            },
        ),
    ];
    let mut lib = library();
    let mut root = post();
    root.children.push(Entity::new("mast"));
    lib.insert_prefab(POST, Prefab::new(root));
    for (want, o) in nothing {
        let r = resolve(&scene(vec![o]), &lib, 0.0);
        assert_eq!(r.warnings.len(), 1, "{want}: {:?}", r.warnings);
        assert!(r.warnings[0].contains(want), "{:?}", r.warnings);
        assert!(r.items.iter().any(|i| i.name == "a/post"), "{want}");
    }
}

/// Added and removed parts at once: the order the overrides are written in
/// does not matter, and one is not the other's target.
#[test]
fn parts_added_and_removed_together() {
    let all = vec![
        Override {
            added: vec![Entity::new("cap").with_model(ModelComponent::new("models/cap"))],
            ..of("")
        },
        Override {
            removed: true,
            ..of("base")
        },
        Override {
            removed: true,
            ..of("arm/lamp")
        },
        Override {
            tint: Some([1, 2, 3, 255]),
            ..of("arm")
        },
    ];
    let names = |overrides: Vec<Override>| {
        let r = resolve(&scene(overrides), &library(), 0.0);
        // (The arm's block names the lamp it lost.)
        assert_eq!(r.warnings.len(), 1, "{:?}", r.warnings);
        let ours = r.items.iter().filter(|i| i.name.starts_with("a/"));
        ours.map(|i| i.name.clone()).collect::<Vec<_>>()
    };
    let want = ["a/post", "a/post/arm", "a/post/cap"];
    assert_eq!(names(all.clone()), want);
    let turned: Vec<_> = all.into_iter().rev().collect();
    assert_eq!(names(turned), want);
    // Two of one parent, and one under another that goes too.
    let gone = |t: &str| Override {
        removed: true,
        ..of(t)
    };
    let all = ["arm", "base", "arm/lamp"].map(gone).to_vec();
    let r = resolve(&scene(all), &library(), 0.0);
    let ours = r.items.iter().filter(|i| i.name.starts_with("a/"));
    assert_eq!(ours.count(), 1, "the root alone");
}

/// The acceptance of the issue: one goes to the prefab, the others stay, and
/// the instance looks as it did.
#[test]
fn applying_one_leaves_the_others() {
    let mut whole = Vec::new();
    let mut all: Vec<Changed> = Vec::new();
    for (what, o, _) in kinds() {
        // (A model's own material is part of it.)
        let own = matches!(what, Changed::Material | Changed::Tint);
        if !own && !all.contains(&what) {
            all.push(what);
            whole.push(o);
        }
    }
    let n = all.len();
    for which in 0..n {
        let mut lib = library();
        let mut s = scene(whole.clone());
        let before = made(&s, &lib);
        let change = s.entities[0].prefab.as_ref().unwrap().changes()[which].clone();
        let given = lib.apply_change_to_prefab(&mut s, &[0], &change).unwrap();
        assert_eq!((given.prefab.as_str(), given.stale.len()), (POST, 0));
        let left = s.entities[0].prefab.as_ref().unwrap().changes();
        let whats: Vec<_> = left.iter().map(|c| c.what.clone()).collect();
        let mut want = all.clone();
        want.remove(which);
        assert_eq!(whats, want, "{change}");
        // `a` is what it was; `b` has the change, and only that.
        let only = |all: Vec<(Vec<u8>, String, Vec<String>)>| all;
        let mut alone = s.clone();
        alone.entities[1].prefab = Some(PrefabInstance::new("prefabs/before"));
        lib.insert_prefab("prefabs/before", Prefab::new(post()));
        assert!(only(made(&alone, &lib)) == before, "{change}: `a` changed");
        let mut fresh = library();
        let mut one = scene(Vec::new());
        let o = whole[which].clone();
        one.entities[1].prefab.as_mut().unwrap().overrides = vec![o];
        let mut now = s.clone();
        now.entities[0].prefab = Some(PrefabInstance::new("prefabs/before"));
        assert!(
            made(&now, &lib) == made(&one, &fresh),
            "{change}: `b` is not the prefab with it"
        );
        // The file says what the library has.
        let text = given.content.to_ron();
        fresh.insert_prefab(POST, Prefab::from_ron(&text).unwrap());
        assert_eq!(fresh.prefabs[POST].root, lib.prefabs[POST].root);
        // It is gone: applying it again says so.
        if left.iter().all(|c| c.at != change.at) {
            let again = lib.apply_change_to_prefab(&mut s, &[0], &change);
            assert!(again.is_err(), "{change}");
        }
    }
}

/// A part removed in the prefab takes what the instance said of it along.
#[test]
fn removing_a_part_everywhere_leaves_nothing_said_of_it() {
    let mut lib = library();
    let mut s = scene(vec![
        Override {
            tint: Some([1, 2, 3, 255]),
            ..of("arm/lamp")
        },
        Override {
            removed: true,
            ..of("arm")
        },
        Override {
            visible: Some(false),
            ..of("base")
        },
    ]);
    let i = s.entities[0].prefab.as_ref().unwrap();
    let removed = i.changes()[1].clone();
    assert_eq!(removed.what, Changed::Removed);
    lib.apply_change_to_prefab(&mut s, &[0], &removed).unwrap();
    let left = &s.entities[0].prefab.as_ref().unwrap().overrides;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].target, "base");
    // Of a variant too, which had a tint of its own on that part.
    let (mut lib, mut s) = with_variant();
    s.entities[0].prefab.as_mut().unwrap().overrides = vec![Override {
        removed: true,
        ..of("arm")
    }];
    lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
    let own = &lib.prefabs[RED].base.as_ref().unwrap().overrides;
    let of_arm: Vec<_> = own.iter().filter(|o| o.target == "arm").collect();
    let gone = Override {
        removed: true,
        ..of("arm")
    };
    assert_eq!(of_arm, [&gone]);
}

/// What names a part of the instance is written from the prefab's root in the
/// prefab; what names something of the scene can not go there.
#[test]
fn a_reference_goes_to_the_prefab_as_its_own() {
    let mut lib = library();
    let points = |to: &str| {
        scene(vec![Override {
            props: vec![field("lamp", PropValue::Entity(to.into()))],
            ..of("arm")
        }])
    };
    let mut s = points("a/post/base");
    let c = s.entities[0].prefab.as_ref().unwrap().changes()[0].clone();
    lib.apply_change_to_prefab(&mut s, &[0], &c).unwrap();
    let arm = &lib.prefabs[POST].root.children[0];
    let lamp = arm.blocks().next().unwrap().get("lamp").cloned();
    assert_eq!(lamp, Some(PropValue::Entity("./base".into())));
    assert!(resolve(&s, &lib, 0.0).warnings.is_empty());

    let mut lib = library();
    let mut s = points("guard");
    let before = s.clone();
    let c = s.entities[0].prefab.as_ref().unwrap().changes()[0].clone();
    let e = lib.apply_change_to_prefab(&mut s, &[0], &c).unwrap_err();
    assert!(e.contains("`guard`") && e.contains("`arm`"), "{e}");
    let e = lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap_err();
    assert!(e.contains("`guard`"), "{e}");
    assert_eq!(s, before, "refused, nothing changes");
    assert_eq!(lib.prefabs[POST].root, post());
}

fn variant() -> Prefab {
    Prefab::from_ron(
        r#"(version: 14, base: (path: "prefabs/post", overrides: [
            (target: "arm", tint: Some((200, 0, 0, 255))),
            (target: "", added: [(name: "flag", model: Some((path: "models/flag")))]),
        ]))"#,
    )
    .unwrap()
}

const RED: &str = "prefabs/red";

fn with_variant() -> (Library, Scene) {
    let mut lib = library();
    lib.insert_prefab(RED, variant());
    let mut s = scene(Vec::new());
    s.entities[0].prefab = Some(PrefabInstance::new(RED));
    (lib, s)
}

#[test]
fn a_variant_is_its_base_and_what_it_changes() {
    let (lib, s) = with_variant();
    let hand = by_hand(|r| {
        r.children[0].model.as_mut().unwrap().tint = Some([200, 0, 0, 255]);
        let flag = ModelComponent::new("models/flag");
        r.children.push(Entity::new("flag").with_model(flag));
    });
    assert!(made(&s, &lib) == hand);
    // Its file keeps the base's name and the changes, not the tree.
    let text = lib.prefabs[RED].to_ron();
    assert!(
        !text.contains("models/arm") && text.contains("base: ("),
        "{text}"
    );
    assert_eq!(Prefab::from_ron(&text).unwrap(), variant());
    let disk = format!("// The red one.\n{text}");
    let mut edited = lib.prefabs[RED].clone();
    edited.base.as_mut().unwrap().overrides[0].tint = Some([1, 0, 0, 255]);
    let saved = edited.to_ron_over(&disk);
    assert!(saved.starts_with("// The red one.\n"), "{saved}");
    assert!(saved.contains("(1, 0, 0, 255)"), "{saved}");
}

/// The acceptance of the issue: what changes in the base changes in it, but
/// where it has its own.
#[test]
fn a_variant_follows_its_base() {
    let (mut lib, s) = with_variant();
    // A variant of the variant too.
    let blue = PrefabInstance {
        path: RED.into(),
        overrides: vec![Override {
            visible: Some(false),
            ..of("base")
        }],
    };
    lib.insert_prefab("prefabs/blue", Prefab::variant(blue));
    let mut root = post();
    root.children[0].model = Some(ModelComponent {
        tint: Some([0, 0, 9, 255]),
        ..ModelComponent::new("models/long-arm")
    });
    root.children.push(Entity::new("bell"));
    lib.insert_prefab(POST, Prefab::new(root));
    for name in [RED, "prefabs/blue"] {
        let r = &lib.prefabs[name].root;
        let arm = r.children[0].model.as_ref().unwrap();
        assert_eq!(arm.path, "models/long-arm", "{name}: the base's");
        assert_eq!(arm.tint, Some([200, 0, 0, 255]), "{name}: its own");
        let names: Vec<_> = r.children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["arm", "base", "bell", "flag"], "{name}");
        assert_eq!(r.children[1].visible, name == RED);
    }
    assert!(resolve(&s, &lib, 0.0).warnings.is_empty());

    // From the files, when only the base's is written again.
    let dir = std::env::temp_dir().join(format!("trino-variant-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    let file = |name: &str| Library::prefab_file(&dir, name);
    // (Read in the order of the names: a base after its variant.)
    variant().save(&file("prefabs/a-red")).unwrap();
    Prefab::new(post()).save(&file(POST)).unwrap();
    let mut lib = Library::load(&dir);
    assert!(lib.errors.is_empty(), "{:?}", lib.errors);
    let children = |lib: &Library| lib.prefabs["prefabs/a-red"].root.children.len();
    assert_eq!(children(&lib), 3);
    let mut root = post();
    root.children.push(Entity::new("bell"));
    Prefab::new(root).save(&file(POST)).unwrap();
    lib.reload_file(&dir, &file(POST)).unwrap();
    assert_eq!(children(&lib), 4);
    std::fs::remove_file(file(POST)).unwrap();
    lib.reload_file(&dir, &file(POST)).unwrap();
    assert!(
        lib.broken("prefabs/a-red")
            .unwrap()
            .contains("not a prefab")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_variant_without_a_base_says_so() {
    let lib_of = |bases: &[(&str, &str)]| {
        let mut lib = library();
        for (name, base) in bases {
            lib.insert_prefab(*name, Prefab::variant(PrefabInstance::new(*base)));
        }
        lib
    };
    let said = |lib: &Library, path: &str| {
        let mut s = scene(Vec::new());
        s.entities[0].prefab = Some(PrefabInstance::new(path));
        resolve(&s, lib, 0.0).warnings
    };
    let gone = lib_of(&[("prefabs/x", "prefabs/none"), ("prefabs/y", "prefabs/x")]);
    let one = said(&gone, "prefabs/x");
    assert!(one[0].contains("`prefabs/none` is not a prefab"), "{one:?}");
    let two = said(&gone, "prefabs/y");
    assert!(two[0].contains("`prefabs/x` can not be used"), "{two:?}");
    let round = lib_of(&[("prefabs/x", "prefabs/y"), ("prefabs/y", "prefabs/x")]);
    let r = said(&round, "prefabs/x");
    assert!(r[0].contains("comes from it"), "{r:?}");
    assert!(
        lib_of(&[("prefabs/x", "prefabs/x")])
            .broken("prefabs/x")
            .is_some()
    );
    // With the base there again, it is whole.
    let mut back = gone;
    back.insert_prefab("prefabs/none", Prefab::new(post()));
    assert!(said(&back, "prefabs/y").is_empty());
    assert!(
        Prefab::from_ron("(version: 14)")
            .unwrap_err()
            .contains("base")
    );
    let both = "(version: 14, base: (path: \"prefabs/post\"), root: (name: \"x\"))";
    assert!(
        Prefab::from_ron(both)
            .unwrap_err()
            .contains("a variant's root")
    );
}

/// What a variant changes that its base lost is said once, however many
/// instances there are of it and of its variants.
#[test]
fn a_variants_own_problems_are_said_once() {
    let mut lib = library();
    let mut red = variant();
    let overrides = &mut red.base.as_mut().unwrap().overrides;
    overrides.push(Override {
        visible: Some(true),
        ..of("leg")
    });
    overrides.push(Override {
        props: vec![field("gone", PropValue::I32(1))],
        ..of("arm")
    });
    lib.insert_prefab(RED, red);
    lib.insert_prefab("prefabs/blue", Prefab::variant(PrefabInstance::new(RED)));
    let mut s = scene(Vec::new());
    s.entities[0].prefab = Some(PrefabInstance::new(RED));
    s.entities[1].prefab = Some(PrefabInstance::new("prefabs/blue"));
    let r = resolve(&s, &lib, 0.0);
    let of_red = |w: &&String| w.starts_with("prefab `prefabs/red`: ");
    assert_eq!(
        r.warnings.iter().filter(of_red).count(),
        2,
        "{:?}",
        r.warnings
    );
    assert_eq!(r.warnings.len(), 2, "{:?}", r.warnings);
    let a = trino_scene::authored(&s, &lib);
    assert_eq!(
        a.problems.iter().filter(of_red).count(),
        2,
        "{:?}",
        a.problems
    );
}

/// Applied to a variant, a change is the variant's own: the base stays.
#[test]
fn a_change_given_to_a_variant_is_its_own() {
    for (what, o, _) in kinds() {
        let (mut lib, mut s) = with_variant();
        s.entities[0].prefab.as_mut().unwrap().overrides = vec![o];
        let before = made(&s, &lib);
        let c = s.entities[0].prefab.as_ref().unwrap().changes()[0].clone();
        let given = lib.apply_change_to_prefab(&mut s, &[0], &c).unwrap();
        assert_eq!(given.stale, Vec::<String>::new(), "{what}");
        assert!(s.entities[0].prefab.as_ref().unwrap().overrides.is_empty());
        assert_eq!(lib.prefabs[POST].root, post(), "{what}: the base");
        // (What it adds goes after what the variant adds in both.)
        assert!(made(&s, &lib) == before, "{what}: the instance looks other");
        let text = given.content.to_ron();
        assert_eq!(Prefab::from_ron(&text).unwrap().base, given.content.base);
    }
    // To a part the variant added: in the entity it added.
    let (mut lib, mut s) = with_variant();
    s.entities[0].prefab.as_mut().unwrap().overrides = vec![Override {
        tint: Some([5, 5, 5, 255]),
        ..of("flag")
    }];
    lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
    let base = lib.prefabs[RED].base.clone().unwrap();
    assert_eq!(base.overrides.len(), 2);
    let flag = base.overrides[1].added[0].model.as_ref().unwrap();
    assert_eq!(flag.tint, Some([5, 5, 5, 255]));
    // And removing that part takes it out of what is added.
    s.entities[0].prefab.as_mut().unwrap().overrides = vec![Override {
        removed: true,
        ..of("flag")
    }];
    lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
    assert_eq!(lib.prefabs[RED].base.as_ref().unwrap().overrides.len(), 1);
    // The base's part it removes is gone, with what it said of it.
    s.entities[0].prefab.as_mut().unwrap().overrides = vec![Override {
        removed: true,
        ..of("arm")
    }];
    lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
    let left = &lib.prefabs[RED].base.as_ref().unwrap().overrides;
    assert!(left.len() == 1 && left[0].removed, "{left:?}");
    assert_eq!(lib.prefabs[RED].root.children.len(), 1);
    // Nothing goes to a part that is not there any more.
    s.entities[0].prefab.as_mut().unwrap().overrides = vec![Override {
        visible: Some(false),
        ..of("arm")
    }];
    let given = lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
    assert_eq!(given.stale, ["arm"]);
}

/// A value of the first block written by its key and the same by its block
/// are one: the newer stays.
#[test]
fn the_first_block_is_one_whichever_way_it_is_named() {
    let by_block = |v: f32| Override {
        blocks: vec![BlockOverride {
            kind: "swing".into(),
            fields: vec![field("reach", PropValue::F32(v))],
            ..BlockOverride::default()
        }],
        ..of("arm")
    };
    let by_key = |v: f32| Override {
        props: vec![field("reach", PropValue::F32(v))],
        ..of("arm")
    };
    for (first, then) in [(by_block(1.0), by_key(2.0)), (by_key(1.0), by_block(2.0))] {
        let (mut lib, mut s) = with_variant();
        for o in [first, then] {
            s.entities[0].prefab.as_mut().unwrap().overrides = vec![o];
            lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
        }
        let arm = &lib.prefabs[RED].root.children[0];
        let reach = arm.blocks().next().unwrap().get("reach").cloned();
        assert_eq!(reach, Some(PropValue::F32(2.0)));
        let own = &lib.prefabs[RED].base.as_ref().unwrap().overrides[0];
        let said = own.props.len() + own.blocks.iter().map(|b| b.fields.len()).sum::<usize>();
        assert_eq!(said, 1, "{own:?}");
    }
}

/// A whole model given to a part takes the place of the material and the tint
/// that were given over the one it had.
#[test]
fn a_whole_model_takes_the_place_of_what_was_over_the_old_one() {
    let (mut lib, mut s) = with_variant();
    let bare = ModelComponent::new("models/bare-arm");
    s.entities[0].prefab.as_mut().unwrap().overrides = vec![Override {
        model: Some(Swap::Replace(bare.clone())),
        ..of("arm")
    }];
    let before = made(&s, &lib);
    lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
    assert_eq!(lib.prefabs[RED].root.children[0].model, Some(bare));
    assert!(made(&s, &lib) == before);
}

#[test]
fn an_instance_becomes_a_variant() {
    let mut lib = library();
    let mut s = scene(vec![
        Override {
            tint: Some([1, 2, 3, 255]),
            ..of("arm")
        },
        Override {
            props: vec![field("lamp", PropValue::Entity("a/post/base".into()))],
            ..of("arm")
        },
    ]);
    let before = made(&s, &lib);
    let given = lib.make_variant(&mut s, &[0], "prefabs/mine").unwrap();
    assert_eq!((given.stale.len(), given.unfit.len()), (0, 0));
    let p = given.content;
    assert_eq!(p.base.as_ref().unwrap().path, POST);
    assert!(p.absolute_refs().is_empty(), "{:?}", p.absolute_refs());
    let i = s.entities[0].prefab.as_ref().unwrap();
    assert_eq!(*i, PrefabInstance::new("prefabs/mine"));
    assert!(made(&s, &lib) == before);
    assert!(lib.contains("prefabs/mine", POST) && !lib.contains(POST, "prefabs/mine"));
    assert!(lib.make_variant(&mut s, &[0], "prefabs/mine").is_err());
    assert!(lib.make_variant(&mut s, &[2], "prefabs/guard").is_err());
}

/// An entity that is the prefab by hand becomes an instance with no change;
/// each difference becomes the change that says it.
#[test]
fn an_entity_becomes_an_instance_that_looks_the_same() {
    let lib = library();
    for (what, o, by) in
        kinds()
            .into_iter()
            .chain([(Changed::Visible, Override::default(), (|_| {}) as Edit)])
    {
        let plain = o.is_empty();
        let mut hand = post();
        by(&mut hand);
        let mut s = scene(Vec::new());
        hand.name = "a".into();
        hand.transform.pos = [3.0, 0.0, 0.0];
        // (In the scene, by its name path there.)
        let lamp = hand.children[0].blocks_mut().next().unwrap();
        lamp.fields[1].value = PropValue::Entity("a/arm/lamp".into());
        s.entities[0] = hand;
        let at = PropValue::Entity("a/arm".into());
        s.entities[2].blocks_mut().next().unwrap().fields[0].value = at;
        let done = lib.replace_with(&mut s, &[vec![0]], POST, true).unwrap();
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].lost, Vec::<String>::new(), "{what}");
        let whats: Vec<_> = done[0].changes.iter().map(|c| c.what.clone()).collect();
        match plain {
            true => assert!(whats.is_empty(), "{whats:?}"),
            // (A part with several blocks: by the block.)
            false if what == Changed::Prop("reach".into()) => {
                assert_eq!(whats[0].to_string(), "swing: reach");
            }
            false => assert_eq!(whats, std::slice::from_ref(&what)),
        }
        // What pointed at its part still does.
        let guard = s.entities[2].blocks().next().unwrap().get("at").cloned();
        assert_eq!(guard, Some(PropValue::Entity("a/post/arm".into())));
        // It bakes as the instance with that override.
        let mut want = scene(if plain { vec![] } else { vec![o] });
        want.entities[2] = s.entities[2].clone();
        assert!(made(&s, &lib) == made(&want, &lib), "{what}");
    }
}

#[test]
fn a_replacement_says_what_it_can_not_keep() {
    let lib = library();
    let mut hand = post();
    hand.name = "a".into();
    hand.transform.pos = [1.0, 2.0, 3.0];
    hand.transform.scale = [2.0, 2.0, 2.0];
    hand.visible = false;
    hand.tags = vec!["door".into()];
    hand.children[1].tags = vec!["floor".into()];
    hand.children.push(Entity::new("cat"));
    let mut other = Entity::new("other");
    let near = field("near", PropValue::Entity("a/cat".into()));
    other.set_blocks(vec![block("guard", vec![near.clone()])]);
    let mut s = Scene::new("s");
    s.entities = vec![hand.clone(), other];
    let mut report = s.clone();
    let said = lib
        .replace_with(&mut report, &[vec![0], vec![0, 1]], POST, false)
        .unwrap();
    // The root's tags have no override; the base is replaced whole.
    assert_eq!(said[0].lost, ["a: tags"]);
    let whats: Vec<_> = said[0].changes.iter().map(|c| c.to_string()).collect();
    assert_eq!(whats, ["added base", "base: removed"]);
    let e = &report.entities[0];
    assert_eq!(*e.prefab.as_ref().unwrap(), PrefabInstance::new(POST));
    // Its place, its name and what the prefab has nothing of stay.
    assert_eq!((e.transform, e.visible), (hand.transform, false));
    assert_eq!(e.children, [Entity::new("cat")]);
    assert!(e.tags.is_empty() && e.model.is_none());
    // Kept, the part is as it was.
    lib.replace_with(&mut s, &[vec![0]], POST, true).unwrap();
    let (tree, stale) = lib.expand(s.entities[0].prefab.as_ref().unwrap()).unwrap();
    assert!(stale.is_empty());
    assert_eq!(tree.children[1], hand.children[1]);
    // The child that stayed is where it was, and so is what names it.
    let guard = s.entities[1].blocks().next().unwrap();
    assert_eq!(guard.fields, [near]);
    assert!(
        lib.replace_with(&mut s, &[vec![0]], "prefabs/none", true)
            .is_err()
    );
}

/// An instance of one prefab becomes one of another, with what it changed.
#[test]
fn an_instance_becomes_one_of_another_prefab() {
    let mut lib = library();
    let mut tall = post();
    tall.name = "tall".into();
    tall.children[1].model = Some(ModelComponent::new("models/big-base"));
    lib.insert_prefab("prefabs/tall", Prefab::new(tall));
    let mut s = scene(vec![Override {
        tint: Some([1, 2, 3, 255]),
        ..of("arm")
    }]);
    s.entities[0].children.push(Entity::new("cat"));
    s.entities[0].tags = vec!["door".into()];
    let to = [vec![0], vec![1]];
    let mut plain = s.clone();
    let done = lib
        .replace_with(&mut plain, &to, "prefabs/tall", false)
        .unwrap();
    assert_eq!(done.len(), 2);
    let a = &plain.entities[0];
    assert_eq!(
        *a.prefab.as_ref().unwrap(),
        PrefabInstance::new("prefabs/tall")
    );
    assert_eq!((a.children.len(), a.tags.len()), (1, 1), "its own stay");
    let guard = plain.entities[2]
        .blocks()
        .next()
        .unwrap()
        .get("at")
        .cloned();
    assert_eq!(guard, Some(PropValue::Entity("b/tall/arm".into())));
    assert!(resolve(&plain, &lib, 0.0).warnings.is_empty());
    let done = lib.replace_with(&mut s, &to, "prefabs/tall", true).unwrap();
    let whats: Vec<_> = done[0].changes.iter().map(|c| c.to_string()).collect();
    assert_eq!(whats, ["arm: tint", "base: model"]);
}

/// A prefab being edited is a scene of its root: names there are from the
/// scene's root while an edit runs, and from the prefab's after it.
#[test]
fn a_prefab_is_edited_as_a_scene() {
    let mut document = Scene::new("post");
    document.entities = vec![post()];
    let before = document.clone();
    let lamp = |s: &Scene| {
        let arm = s.entities[0].children.iter().find(|c| c.name == "arm");
        arm.unwrap().blocks().next().unwrap().get("lamp").cloned()
    };
    let inside = prefab_as_scene(&mut document, |s| lamp(s));
    assert_eq!(inside, Some(PropValue::Entity("post/arm/lamp".into())));
    assert_eq!(document, before);
}

/// The tree of an instance, worked on as if it were the prefab, is the
/// instance with that change: each kind of it.
#[test]
fn an_edited_instance_says_what_was_changed() {
    let lib = library();
    let tree = |i: &PrefabInstance| lib.expand(i).unwrap().0;
    for (what, want, edit) in kinds() {
        let mut inst = PrefabInstance::new(POST);
        let mut edited = tree(&inst);
        edit(&mut edited);
        assert_eq!(change(&lib, &mut inst, &edited), Ok(true), "{what}");
        // (The same in one change, if not always in the same words: a
        // model's material in it or over it, a value by its key or its block.)
        let said = inst.changes();
        assert!(said.len() == 1 && said[0].target == want.target, "{said:?}");
        assert_eq!(tree(&inst), edited, "{what}");
        // Again: nothing is left to say.
        assert_eq!(change(&lib, &mut inst, &edited), Ok(false), "{what}");
        // And back: it follows its prefab again.
        assert_eq!(change(&lib, &mut inst, &post()), Ok(true), "{what}");
        assert_eq!(inst.changes(), [], "{what}");
    }
}

/// What the instance said of something else stays as it was written: a change
/// of a part that is gone, one with the prefab's own value, their order.
#[test]
fn an_edit_leaves_the_other_changes_alone() {
    let lib = library();
    let gone = Override {
        visible: Some(false),
        ..of("antenna")
    };
    let same = Override {
        visible: Some(true),
        ..of("base")
    };
    let arm = Override {
        tint: Some([1, 2, 3, 255]),
        ..of("arm")
    };
    let mut inst = PrefabInstance {
        path: POST.into(),
        overrides: vec![gone.clone(), same.clone(), arm.clone()],
    };
    let mut edited = lib.expand(&inst).unwrap().0;
    edited.children[0].transform.scale = [2.0; 3];
    assert_eq!(change(&lib, &mut inst, &edited), Ok(true));
    let mut both = arm.clone();
    both.transform.scale = Some([2.0; 3]);
    assert_eq!(inst.overrides, [gone.clone(), same.clone(), both]);
    // The scale back to the prefab's: only that goes.
    edited.children[0].transform.scale = [1.0; 3];
    assert_eq!(change(&lib, &mut inst, &edited), Ok(true));
    assert_eq!(inst.overrides, [gone.clone(), same.clone(), arm.clone()]);
    // The same kind of change as the other two have: only the arm's goes.
    for visible in [false, true] {
        edited.children[0].visible = visible;
        assert_eq!(change(&lib, &mut inst, &edited), Ok(true));
    }
    assert_eq!(inst.overrides, [gone, same, arm]);
}

/// A part of the instance's own under the name of one it took out: an edit is
/// of the one that is there.
#[test]
fn an_edit_of_what_took_a_parts_place_goes_in_it() {
    let lib = library();
    let mut inst = PrefabInstance::new(POST);
    inst.overrides = vec![
        Override {
            removed: true,
            ..of("arm")
        },
        Override {
            added: vec![Entity::new("arm").with_model(ModelComponent::new("models/hook"))],
            ..of("")
        },
    ];
    let edits: [Edit; 2] = [
        |r| r.children[1].model.as_mut().unwrap().tint = Some([1, 2, 3, 255]),
        |r| r.children[1].tags = vec!["blue".into()],
    ];
    for edit in edits {
        let mut edited = lib.expand(&inst).unwrap().0;
        edit(&mut edited);
        assert_eq!(change(&lib, &mut inst, &edited), Ok(true));
        assert_eq!(lib.expand(&inst).unwrap(), (edited.clone(), Vec::new()));
        let [out, own] = &inst.overrides[..] else {
            panic!("{:?}", inst.overrides);
        };
        assert!(out.removed && own.added == [edited.children[1].clone()]);
    }
}

/// In what the instance added, anything goes; in a part of the prefab, what
/// no override says is refused, and nothing of the edit is done.
#[test]
fn an_edit_no_override_can_say_is_refused() {
    let lib = library();
    let mut inst = PrefabInstance::new(POST);
    let mut edited = post();
    edited.children[0].children.push(Entity::new("flag"));
    assert_eq!(change(&lib, &mut inst, &edited), Ok(true));
    let before = inst.clone();
    edited.children[0].children[1].tags = vec!["blue".into()];
    assert_eq!(change(&lib, &mut inst, &edited), Ok(true));
    assert_eq!(lib.expand(&inst).unwrap().0, edited);
    let added = &inst.overrides[0].added;
    assert!(inst.overrides.len() == 1 && added.len() == 1 && added[0].tags == ["blue"]);
    // The arm's own tags, with a change that could be said beside it.
    let was = (before, inst.clone());
    assert_ne!(was.0, was.1);
    edited.visible = false;
    edited.children[0].tags = vec!["red".into()];
    let e = lib.edit_instance(&mut inst, &edited).unwrap_err();
    assert!(e.starts_with("`arm` can not have its own tags"), "{e}");
    edited.children[0].tags.clear();
    edited.tags = vec!["red".into()];
    edited.outline = Some(Default::default());
    let e = lib.edit_instance(&mut inst, &edited).unwrap_err();
    let want = "`post` can not have its own tags, outline in an instance";
    assert!(e.starts_with(want), "{e}");
    assert_eq!(inst, was.1);
}

/// A change that means nothing to the prefab: alone it is refused and stays;
/// with the others it goes nowhere, and is said.
#[test]
fn a_change_the_prefab_has_no_place_for_is_said() {
    let of_arm = |fields| Override {
        props: fields,
        ..of("arm")
    };
    let cases = [
        (
            of_arm(vec![field("speed", PropValue::F32(1.0))]),
            "sets the prop `speed`",
        ),
        (
            of_arm(vec![field("reach", PropValue::I32(1))]),
            "sets the prop `reach` as",
        ),
        (
            Override {
                light: Some(Swap::Remove),
                ..of("base")
            },
            "removes its light",
        ),
    ];
    for (o, want) in cases {
        let (mut lib, mut s) = (library(), scene(vec![o.clone()]));
        let before = s.clone();
        let change = s.entities[0].prefab.as_ref().unwrap().changes()[0].clone();
        let e = lib.apply_change_to_prefab(&mut s, &[0], &change);
        let e = e.unwrap_err();
        assert!(e.contains(want), "{e}");
        assert_eq!((&s, &lib.prefabs[POST].root), (&before, &post()));
        // With one that is fine.
        let fine = Override {
            visible: Some(false),
            ..of("base")
        };
        let i = s.entities[0].prefab.as_mut().unwrap();
        i.overrides.push(fine);
        let given = lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
        assert_eq!(given.stale, [""; 0]);
        assert!(given.unfit.len() == 1 && given.unfit[0].contains(want));
        let mut root = post();
        root.children[1].visible = false;
        assert_eq!(lib.prefabs[POST].root, root);
    }
    let gone = Override {
        visible: Some(false),
        ..of("antenna")
    };
    let (mut lib, mut s) = (library(), scene(vec![gone]));
    let change = s.entities[0].prefab.as_ref().unwrap().changes()[0].clone();
    let e = lib.apply_change_to_prefab(&mut s, &[0], &change);
    assert_eq!(e.unwrap_err(), "`antenna` is not in `prefabs/post`");
    assert_eq!(s.entities[0].prefab.as_ref().unwrap().overrides.len(), 1);
}

/// An instance opened in its scene is edited like any other entity: closed, it
/// has that change, and what is around it is where it was.
#[test]
fn an_opened_instance_is_edited_in_its_scene() {
    let lib = library();
    for (what, _, edit) in kinds() {
        let mut s = scene(Vec::new());
        s.entities[0].children = vec![Entity::new("sign")];
        let before = s.clone();
        let opened = lib.open_instance(&mut s, &[0]).unwrap();
        assert_eq!((&opened.path[..], opened.at), (&[0][..], 1));
        assert!(s.entities[0].prefab.is_none());
        assert_eq!(s.draw_name(&[0, 1, 0]).unwrap(), "a/post/arm");
        edit(&mut s.entities[0].children[1]);
        assert_eq!(close(&lib, &mut s, &opened), Ok(true), "{what}");
        assert_eq!(s.entities[0].children, before.entities[0].children);
        assert_eq!(s.entities[1..], before.entities[1..]);
        s.entities[0].children.clear();
        assert!(made(&s, &lib) == by_hand(edit), "{what}");
    }
}

/// Nothing changed is nothing written, whatever the instance says.
#[test]
fn an_instance_opened_and_closed_is_what_it_was() {
    let lib = library();
    let lamp = |to: &str| Override {
        props: vec![field("lamp", PropValue::Entity(to.into()))],
        ..of("arm")
    };
    let gone = Override {
        visible: Some(false),
        ..of("antenna")
    };
    // (`a/post/base` is a part's name from the scene: it stays as written.)
    for o in [lamp("a/post/base"), lamp("./base"), lamp("guard"), gone] {
        let mut s = scene(vec![o]);
        let before = s.clone();
        let opened = lib.open_instance(&mut s, &[0]).unwrap();
        assert_eq!(close(&lib, &mut s, &opened), Ok(false));
        assert_eq!(s, before);
    }
}

/// In an opened or unpacked instance, the parts name one another as the scene
/// does; closed, from the root of the instance.
#[test]
fn the_references_of_an_opened_instance_lead_where_they_did() {
    let lib = library();
    let mut s = scene(Vec::new());
    let closed = made(&s, &lib);
    let lamp = |e: &Entity| e.blocks().next().unwrap().fields[1].value.clone();
    let opened = lib.open_instance(&mut s, &[0]).unwrap();
    let to = PropValue::Entity("a/post/arm/lamp".into());
    assert_eq!(lamp(&s.entities[0].children[0].children[0]), to);
    let mut unpacked = scene(Vec::new());
    lib.unpack(&mut unpacked, &[0]).unwrap();
    assert_eq!(unpacked, s);
    assert!(made(&unpacked, &lib) == closed);
    for (to, want) in [("a/post/base", "./base"), ("guard", "guard")] {
        let mut s = s.clone();
        let arm = &mut s.entities[0].children[0].children[0];
        arm.blocks_mut().next().unwrap().fields[1].value = PropValue::Entity(to.into());
        let changed = close(&lib, &mut s, &opened);
        assert_eq!(changed, Ok(true));
        let i = s.entities[0].prefab.as_ref().unwrap();
        assert_eq!(i.changes().len(), 1);
        let (tree, _) = lib.expand(i).unwrap();
        assert_eq!(lamp(&tree.children[0]), PropValue::Entity(want.into()));
    }
}

/// What an instance can not say is refused with the reason, and it is what it
/// was before it was opened.
#[test]
fn what_an_opened_instance_can_not_say_is_refused() {
    let lib = library();
    let edits: [(Edit, &str); 5] = [
        (|a| a.children[0].name = "pole".into(), "is the root of"),
        (|a| a.children.clear(), "is the root of"),
        (
            |a| a.children[0].children[0].name = "hand".into(),
            "`arm` can not be called `hand` in one instance",
        ),
        (
            |a| a.children[0].children[0].children[0].name = "bulb".into(),
            "`arm/lamp` can not be called `bulb`",
        ),
        (
            |a| a.children[0].children[1].tags = vec!["blue".into()],
            "`base` can not have its own tags",
        ),
    ];
    for (edit, want) in edits {
        let mut s = scene(vec![Override {
            visible: Some(false),
            ..of("arm")
        }]);
        let before = s.clone();
        let opened = lib.open_instance(&mut s, &[0]).unwrap();
        edit(&mut s.entities[0]);
        let e = lib.close_instance(&mut s, &opened).unwrap_err();
        assert!(e.contains(want), "{e}");
        assert_eq!(s, before, "{want}");
    }
    // One that is not there to be opened leaves the scene alone.
    let mut s = scene(Vec::new());
    s.entities[1].prefab.as_mut().unwrap().path = "prefabs/none".into();
    let before = s.clone();
    for path in [&[1][..], &[2], &[9]] {
        lib.open_instance(&mut s, path).unwrap_err();
        lib.unpack(&mut s, path).unwrap_err();
    }
    assert_eq!(s, before);
}

/// An entity put in a part from outside, and a part taken out to the scene.
#[test]
fn entities_go_in_and_out_of_an_opened_instance() {
    let lib = library();
    let mut s = scene(Vec::new());
    let opened = lib.open_instance(&mut s, &[0]).unwrap();
    s.entities[0].children.push(Entity::new("sign"));
    let base = s.entities[0].children[0].children.remove(1);
    let arm = &mut s.entities[0].children[0].children[0];
    arm.children.push(Entity::new("flag"));
    s.entities.push(base.clone());
    // (One came and one went: it may be one that was moved, and that is said.)
    let done = lib.close_instance(&mut s, &opened).unwrap();
    assert!(done.changed);
    let [note] = &done.notes[..] else {
        panic!("{:?}", done.notes);
    };
    assert!(note.starts_with("`base` is not in this instance any more, and `arm/flag` is its own"));
    let a = &s.entities[0];
    assert_eq!(a.children, [Entity::new("sign")]);
    let said = a.prefab.as_ref().unwrap().changes();
    let said: Vec<_> = said.iter().map(|c| c.to_string()).collect();
    assert_eq!(said.len(), 2, "{said:?}");
    let (tree, _) = lib.expand(a.prefab.as_ref().unwrap()).unwrap();
    assert_eq!(tree.children.len(), 1);
    assert_eq!(tree.children[0].children[1].name, "flag");
    assert_eq!(s.entities[3], base);
}

/// The parts are found again when the instance's own children came and went,
/// one with the name of the parts' root too.
#[test]
fn an_opened_instances_own_children_come_and_go() {
    let lib = library();
    type Around = fn(&mut Vec<Entity>);
    let cases: [(Around, &[&str]); 3] = [
        (|c| drop(c.remove(0)), &["lid"]),
        (|c| c.push(Entity::new("post")), &["sign", "lid", "post"]),
        (|c| c.insert(0, Entity::new("cap")), &["cap", "sign", "lid"]),
    ];
    for (around, want) in cases {
        let mut s = scene(Vec::new());
        s.entities[0].children = vec![Entity::new("sign"), Entity::new("lid")];
        let opened = lib.open_instance(&mut s, &[0]).unwrap();
        let children = &mut s.entities[0].children;
        children[opened.at].children[1].visible = false;
        around(children);
        assert_eq!(close(&lib, &mut s, &opened), Ok(true));
        let names: Vec<_> = s.entities[0].children.iter().map(|c| &c.name).collect();
        assert_eq!(names, want);
        let hidden = Override {
            visible: Some(false),
            ..of("base")
        };
        assert_eq!(s.entities[0].prefab.as_ref().unwrap().overrides, [hidden]);
    }
}

/// What the instance added is its own: it is renamed there.
#[test]
fn an_entity_an_instance_added_is_renamed_in_it() {
    let lib = library();
    let mut s = scene(vec![Override {
        added: vec![Entity::new("flag")],
        ..of("arm")
    }]);
    let opened = lib.open_instance(&mut s, &[0]).unwrap();
    let arm = &mut s.entities[0].children[0].children[0];
    arm.children[1].name = "banner".into();
    assert_eq!(close(&lib, &mut s, &opened), Ok(true));
    let banner = Override {
        added: vec![Entity::new("banner")],
        ..of("arm")
    };
    assert_eq!(s.entities[0].prefab.as_ref().unwrap().overrides, [banner]);
}
