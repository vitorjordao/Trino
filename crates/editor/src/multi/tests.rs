//! The pure part of editing several entities as one (issue #330): no window.

use std::collections::BTreeSet;

use trino_scene::props::numbered;
use trino_scene::schema::PropsSchema;
use trino_scene::{
    BlockRef, Entity, LightKindDef, Prefab, PropField, PropValue, PropsComponent, Scene, ShapeDef,
    Target,
};

use super::blocks::{BlockEdit, Which, with_kind};
use super::clip::{Part, copy, paste};
use super::*;
use crate::doc::Doc;

fn entity(ron: &str) -> Entity {
    ron::from_str(ron).unwrap_or_else(|e| panic!("{e}: {ron}"))
}

/// A document with these, the first the active one and all selected.
fn doc(entities: &[&str]) -> Doc {
    let mut s = Scene::new("t");
    s.entities = entities.iter().map(|e| entity(e)).collect();
    let n = s.entities.len();
    let mut d = Doc::scene("t.scene.ron".into(), s, String::new());
    d.select_many((0..n).map(|i| vec![i]).collect());
    d
}

/// A frame of the Inspector: `edit` is what its panels do to the active one.
fn frame(d: &mut Doc, said: &[&str], dragged: bool, edit: impl FnOnce(&mut Entity)) -> Done {
    let was = alone(&mut d.scene, &[0]).unwrap();
    edit(&mut d.scene.entities[0]);
    let said = said.iter().map(|p| At::of(p)).collect();
    let edit = Edit {
        was,
        said,
        reset: Vec::new(),
        each: Vec::new(),
        block: None,
        dragged,
    };
    edit.apply(d, None)
}

/// Two entities with everything an entity can have, all of it different, in
/// the variants of `one`.
const FULL: [&str; 2] = [
    r#"(name: "a", transform: (pos: (1.0, 2.0, 3.0), rot: (4.0, 5.0, 6.0), scale: (7.0, 8.0, 9.0)),
        visible: false, tags: ["x", "y"],
        sprite: Some((path: "sprites/a", flip_x: true, flip_y: false, tint: (1, 2, 3, 4))),
        model: Some((path: "models/a", material: Some("materials/a"), tint: Some((1, 2, 3, 4)),
            anim: Some((clip: "run", speed: 2.0)), lod: [(distance: 5.0, path: Some("models/c"))],
            palette: [(slot: 1, color: Rgb((1, 2, 3)))], materials: ["materials/a", ""])),
        collider: Some((shape: Box(size: (1.0, 2.0, 3.0)), offset: (1.0, 0.0, 0.0), trigger: true)),
        prefab: Some((path: "prefabs/a", overrides: [
            (target: "x", visible: Some(false), material: Some("materials/a"))])),
        sound: Some((path: "sounds/a", radius: 3.0, volume: 0.5)),
        vis: Some(Cell(size: (1.0, 2.0, 3.0), groups: ["g"])),
        shadow: Some((cast: Blob, radius: 0.7, receive: true)),
        glow: Some((radius: 2.0, color: (1, 2, 3, 4), mode: Always)),
        light: Some((kind: Spot(inner: 10.0, outer: 20.0), color: (1, 2, 3), intensity: 2.0,
            radius: 3.0, shadow: Some((strength: 0.5, bias: 0.1, softness: 3, near: 0.2)))),
        character: Some((height: 1.0, radius: 0.2, max_slope_deg: 30.0, step_height: 0.1)),
        outline: Some((color: (1, 2, 3), radius: 2.0, pixels: 3.0)),
        anim_graph: Some((graph: "anim/a", state: "s", params: {"p": 1.0}, root_motion: false)),
        props: Some((kind: "k", enabled: false, fields: [(key: "n", value: I32(1)),
            (key: "l", value: F32s([1.0, 2.0]))])),
        platforms: (n64: Some((scale: Some((0.5, 0.5, 0.5))))))"#,
    r#"(name: "b", transform: (pos: (0.0, 1.0, 1.0), rot: (1.0, 1.0, 1.0), scale: (2.0, 2.0, 2.0)),
        visible: true, tags: ["z"],
        sprite: Some((path: "sprites/b", flip_x: false, flip_y: true, tint: (5, 6, 7, 8))),
        model: Some((path: "models/b", material: Some("materials/b"), tint: None,
            anim: Some((clip: "walk", speed: 1.5)), lod: [(distance: 6.0, path: Some("models/d"))],
            palette: [(slot: 1, color: Rgb((4, 5, 6)))], materials: ["", "materials/b"])),
        collider: Some((shape: Box(size: (4.0, 5.0, 6.0)), offset: (0.0, 1.0, 1.0),
            layer: "water", one_way: true)),
        prefab: Some((path: "prefabs/b", overrides: [(target: "y", tint: Some((1, 2, 3, 4)))])),
        sound: Some((path: "sounds/b", radius: 4.0, volume: 0.6)),
        vis: Some(Cell(size: (4.0, 5.0, 6.0), groups: [])),
        shadow: Some((cast: Mesh, radius: 0.8, receive: false, unshadowed: true)),
        glow: Some((radius: 3.0, color: (5, 6, 7, 8), mode: Baked)),
        light: Some((kind: Spot(inner: 11.0, outer: 21.0), color: (4, 5, 6), intensity: 3.0,
            radius: 4.0, shadow: Some((strength: 0.6, bias: 0.2, softness: 4, near: 0.3)))),
        character: Some((height: 1.1, radius: 0.3, max_slope_deg: 31.0, step_height: 0.2)),
        outline: Some((color: (4, 5, 6), radius: 3.0, pixels: 4.0)),
        anim_graph: Some((graph: "anim/b", params: {"p": 2.0}, root_motion: true)),
        props: Some((kind: "k", enabled: true, fields: [(key: "n", value: I32(2)),
            (key: "l", value: F32s([3.0, 4.0]))])),
        platforms: (n64: Some((scale: Some((0.6, 0.6, 0.6))))))"#,
];

/// Every entity of the scenes and prefabs of the repository, alone, and the
/// two of [`FULL`].
fn all_entities() -> Vec<Entity> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut all: Vec<Entity> = FULL.iter().map(|e| entity(e)).collect();
    let mut files = 0;
    for dir in ["scenes", "prefabs", "xtask/tests/physics_fixtures"] {
        for f in std::fs::read_dir(root.join(dir)).unwrap().flatten() {
            let text = std::fs::read_to_string(f.path()).unwrap_or_default();
            // (Some of the fixtures are wrong on purpose.)
            let scene = match f.path().to_string_lossy() {
                p if p.ends_with(".scene.ron") => Scene::from_ron(&text),
                p if p.ends_with(".prefab.ron") => Prefab::from_ron(&text).map(|p| Scene {
                    entities: vec![p.root],
                    ..Scene::new("prefab")
                }),
                _ => continue,
            };
            let Ok(scene) = scene else { continue };
            files += 1;
            scene.walk(|_, e| {
                let mut e = e.clone();
                e.children.clear();
                all.push(e);
            });
        }
    }
    assert!(files > 10, "{files} of the repository's scenes and prefabs");
    all
}

/// No edit changes nothing, and one that turns an entity into another turns
/// any entity like the first into the same: no field is forgotten, or written
/// where it does not go.
#[test]
fn what_an_edit_gives_is_the_whole_edit() {
    let all = all_entities();
    let kinds = |e: &Entity| -> Vec<(usize, String)> {
        let blocks = numbered(e.blocks());
        blocks.map(|(nth, p)| (nth, p.kind.clone())).collect()
    };
    let mut seen = 0;
    for (i, was) in all.iter().enumerate() {
        differ(was, was, &mut |_| {
            panic!("{} differs from itself", was.name)
        });
        for step in [1, 7, 31, 97] {
            let mut now = all[(i + step) % all.len()].clone();
            now.name.clone_from(&was.name);
            // (Which blocks there are is no field: see `BlockEdit`.)
            if kinds(&now) != kinds(was) {
                now.set_blocks(was.blocks().cloned().collect());
            }
            let mut to = was.clone();
            write(was, &now, &mut to, &[]);
            assert_eq!(to, now, "{} as {i} + {step}", was.name);
            let mut to = now.clone();
            write(was, was, &mut to, &[]);
            assert_eq!(to, now, "no edit");
            // Every place where they differ, given: they are the same.
            let mut said = Vec::new();
            differ(was, &now, &mut |at| said.push(at));
            assert_eq!(said.is_empty(), *was == now);
            // (Twice: what an instance changes is of the prefab, and only
            // compared once they are of the same one.)
            let mut to = now.clone();
            for _ in 0..2 {
                write(was, was, &mut to, &said);
                said.clear();
                differ(was, &to, &mut |at| said.push(at));
            }
            assert_eq!(said, [], "{} given all of its own", was.name);
            seen += 1;
        }
    }
    assert!(seen > 400, "{seen} pairs");
}

/// A field, not the component it is in: what the others have in the rest of
/// it stays, and a field two of them don't share is still mixed.
#[test]
fn a_field_goes_and_the_rest_of_the_component_stays() {
    let mut d = doc(&[
        r#"(name: "a", light: Some((radius: 4.0, intensity: 1.0)))"#,
        r#"(name: "b", light: Some((radius: 6.0, intensity: 2.0)))"#,
        r#"(name: "c", light: Some((radius: 6.0, intensity: 3.0, kind: Spot(inner: 40.0, outer: 50.0))))"#,
        r#"(name: "d")"#,
    ]);
    let light = |d: &Doc, i: usize| d.scene.entities[i].light.clone().unwrap();
    assert!(
        frame(&mut d, &[], false, |e| e.light.as_mut().unwrap().radius =
            9.0)
        .edited
    );
    for (i, intensity) in [1.0, 2.0, 3.0].into_iter().enumerate() {
        assert_eq!(
            (light(&d, i).radius, light(&d, i).intensity),
            (9.0, intensity)
        );
    }
    assert!(
        d.scene.entities[3].light.is_none(),
        "one with none gets none"
    );
    let active = d.scene.entities[0].clone();
    let mixed = Mixed::of(&active, &d.scene.entities[1..]);
    let count = |path: &str| mixed.count(At::of(path));
    assert_eq!(count("light.radius"), 0, "all the same now");
    assert_eq!(count("light.intensity"), 2);
    assert_eq!(count("light.kind.is"), 1);
    assert_eq!((count("light.has"), mixed.others), (1, 3));

    // A kind chosen is everybody's; the cone's numbers only of who has one.
    frame(&mut d, &[], false, |e| {
        e.light.as_mut().unwrap().kind = LightKindDef::SPOT;
    });
    assert_eq!(light(&d, 1).kind, LightKindDef::SPOT);
    assert_eq!(
        light(&d, 2).kind,
        LightKindDef::Spot {
            inner: 40.0,
            outer: 50.0
        },
        "it was one already"
    );
    // The inner cone is held to the outer one in each.
    frame(&mut d, &[], false, |e| {
        let LightKindDef::Spot { inner, outer } = &mut e.light.as_mut().unwrap().kind else {
            panic!()
        };
        *outer = 25.0;
        *inner = inner.min(25.0);
    });
    assert_eq!(
        light(&d, 2).kind,
        LightKindDef::Spot {
            inner: 25.0,
            outer: 25.0
        }
    );
}

/// A component put on goes to those without one, and one taken off goes from
/// all.
#[test]
fn a_component_comes_and_goes_for_all() {
    let own = r#"(name: "b", collider: Some((shape: Sphere(radius: 2.0))))"#;
    let mut d = doc(&[r#"(name: "a")"#, own, r#"(name: "c")"#]);
    let shapes = |d: &Doc| -> Vec<Option<ShapeDef>> {
        let all = d.scene.entities.iter();
        all.map(|e| e.collider.as_ref().map(|c| c.shape.clone()))
            .collect()
    };
    let boxed = ShapeDef::Box { size: [1.0; 3] };
    frame(&mut d, &[], false, |e| {
        e.collider = Some(trino_scene::ColliderComponent {
            shape: ShapeDef::Box { size: [1.0; 3] },
            ..Default::default()
        });
    });
    let sphere = ShapeDef::Sphere { radius: 2.0 };
    let all = [Some(boxed.clone()), Some(sphere), Some(boxed)];
    assert_eq!(shapes(&d), all, "who has one keeps it");
    frame(&mut d, &[], false, |e| e.collider = None);
    assert_eq!(shapes(&d), [None, None, None]);

    // An outline is around a model.
    let model = r#"(name: "a", model: Some((path: "models/a")))"#;
    let mut d = doc(&[model, r#"(name: "b")"#, model]);
    frame(&mut d, &[], false, |e| e.outline = Some(Default::default()));
    let has: Vec<bool> = d
        .scene
        .entities
        .iter()
        .map(|e| e.outline.is_some())
        .collect();
    assert_eq!(has, [true, false, true]);
}

/// The value the active one has already, chosen again, is still given: it is
/// how what is mixed becomes one.
#[test]
fn the_value_shown_can_be_given_to_all() {
    let mut d = doc(&[
        r#"(name: "a", sound: Some((path: "sounds/a", radius: 3.0)))"#,
        r#"(name: "b", sound: Some((path: "sounds/b", radius: 5.0)))"#,
        r#"(name: "c")"#,
    ]);
    assert!(
        !frame(&mut d, &[], false, |_| {}).edited,
        "nothing was done"
    );
    assert!(frame(&mut d, &["sound.radius"], false, |_| {}).edited);
    let b = d.scene.entities[1].sound.clone().unwrap();
    assert_eq!((b.radius, b.path.as_str()), (3.0, "sounds/b"));
    frame(&mut d, &["sound.has"], false, |_| {});
    let c = d.scene.entities[2].sound.clone().unwrap();
    assert_eq!(c, d.scene.entities[0].sound.clone().unwrap());
    let b = d.scene.entities[1].sound.clone().unwrap();
    assert_eq!(b.path, "sounds/b", "who has one keeps it");
}

/// A drag of the transform moves each by as much, from where it was; a number
/// typed is everybody's.
#[test]
fn a_transform_is_dragged_along_and_typed_the_same() {
    let quat = "quat: (0.0, 0.70710677, 0.0, 0.70710677)";
    let b = format!(
        r#"(name: "b", transform: (pos: (10.1, 0.0, 0.0), rot: (0.0, 90.0, 0.0), {quat}, scale: (2.0, 3.0, 0.0)))"#
    );
    let mut d = doc(&[
        r#"(name: "a", transform: (pos: (0.1, 5.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (0.5, 1.0, 0.0)))"#,
        &b,
    ]);
    let of = |d: &Doc| d.scene.entities[1].transform;
    let exact = of(&d).quat;
    assert!(exact.is_some());
    // Many small steps of one drag: no sum of sums.
    for i in 1..=30 {
        frame(&mut d, &[], true, |e| {
            e.transform.pos[0] = (1 + i) as f32 / 10.0
        });
        assert!(!d.commit(false));
    }
    assert_eq!(d.scene.entities[0].transform.pos[0], 3.1);
    assert_eq!(of(&d).pos, [13.1, 0.0, 0.0], "3 more, and only in X");
    frame(&mut d, &[], true, |e| e.transform.rot[1] = 15.0);
    assert_eq!(of(&d).rot, [0.0, 105.0, 0.0]);
    assert_ne!(of(&d).quat, exact);
    frame(&mut d, &[], true, |e| e.transform.rot[1] = 0.0);
    assert_eq!(of(&d).quat, exact, "back where it was, to the bit");
    // A scale grows as many times; from nothing, by as much.
    frame(&mut d, &[], true, |e| e.transform.scale = [0.75, 1.0, 0.2]);
    assert_eq!(of(&d).scale, [3.0, 3.0, 0.2]);
    assert!(d.commit(true));
    assert!(d.undo());
    assert_eq!(of(&d).pos, [10.1, 0.0, 0.0], "one step for all of it");
    assert_eq!(d.scene.entities[0].transform.pos[0], 0.1);

    d.select_many(vec![vec![0], vec![1]]);
    frame(&mut d, &["transform.pos.0"], false, |e| {
        e.transform.pos[0] = 7.0
    });
    assert_eq!(of(&d).pos, [7.0, 0.0, 0.0], "typed: the same, in that axis");
    // Another number dragged is one value: its limits are the widget's.
    d.scene.entities[0].light = Some(Default::default());
    d.scene.entities[1].light = Some(trino_scene::LightComponent {
        radius: 100.0,
        ..Default::default()
    });
    frame(&mut d, &[], true, |e| {
        e.light.as_mut().unwrap().radius = 11.0
    });
    assert_eq!(d.scene.entities[1].light.as_ref().unwrap().radius, 11.0);
}

/// `At::of` counts places in a list as the fields do.
#[test]
fn a_place_has_one_number() {
    let at = At::of("transform").field("pos");
    assert_eq!(At::of("transform.pos"), at);
    let mut seen = BTreeSet::from([at]);
    for i in 0..2000 {
        assert!(seen.insert(at.index(i)), "{i}");
    }
    assert_ne!(At::of("ab.c"), At::of("a.bc"));
}

/// Tags, flags and groups are there or not: one put on or off, whatever else
/// each has.
#[test]
fn a_tag_comes_and_goes_by_itself() {
    let mut d = doc(&[
        r#"(name: "a", tags: ["x", "y"])"#,
        r#"(name: "b", tags: ["z", "y"])"#,
    ]);
    frame(&mut d, &[], false, |e| {
        e.tags.remove(1);
        e.tags.push("new".into());
    });
    assert_eq!(
        d.scene.entities[1].tags,
        ["new", "z"],
        "`y` went, `new` came"
    );
}

/// One element of a list that changed is that one in the others; another
/// length or order is another list.
#[test]
fn a_list_is_edited_by_element_or_replaced() {
    let of = |v: &str| {
        format!(r#"(name: "e", props: Some((kind: "k", fields: [(key: "l", value: I32s({v}))])))"#)
    };
    let l = |d: &Doc, i: usize| match d.scene.entities[i].props.as_ref().unwrap().get("l") {
        Some(PropValue::I32s(l)) => l.clone(),
        other => panic!("{other:?}"),
    };
    let start = [of("[1, 2, 3]"), of("[7, 8]"), of("[9]")];
    let start: Vec<&str> = start.iter().map(String::as_str).collect();
    let set = |e: &mut Entity, v: Vec<i32>| {
        e.props.as_mut().unwrap().fields[0].value = PropValue::I32s(v);
    };
    let mut d = doc(&start);
    frame(&mut d, &[], false, |e| set(e, vec![1, 5, 3]));
    assert_eq!((l(&d, 1), l(&d, 2)), (vec![7, 5], vec![9]));
    frame(&mut d, &[], false, |e| set(e, vec![3, 5, 1]));
    assert_eq!((l(&d, 1), l(&d, 2)), (vec![3, 5, 1], vec![3, 5, 1]));
    let mut d = doc(&start);
    frame(&mut d, &[], false, |e| set(e, vec![1, 2]));
    assert_eq!((l(&d, 1), l(&d, 2)), (vec![1, 2], vec![1, 2]));
}

/// What an instance changes in a part goes to the instances of that prefab,
/// through the entry each has or gets; another prefab has no such part.
#[test]
fn an_override_goes_to_instances_of_the_same_prefab() {
    let mut d = doc(&[
        r#"(name: "a", prefab: Some((path: "prefabs/x", overrides: [(target: "lid", tint: Some((1, 2, 3, 4)))])))"#,
        r#"(name: "b", prefab: Some((path: "prefabs/x", overrides: [(target: "leg", visible: Some(false))])))"#,
        r#"(name: "c", prefab: Some((path: "prefabs/y", overrides: [(target: "lid", visible: Some(false))])))"#,
    ]);
    let inst = |d: &Doc, i: usize| d.scene.entities[i].prefab.clone().unwrap();
    let c = inst(&d, 2);
    frame(&mut d, &[], false, |e| {
        e.prefab.as_mut().unwrap().overrides[0].material = Some("materials/m".into());
    });
    let b = inst(&d, 1);
    assert_eq!(b.overrides.len(), 2);
    let lid = fields::override_of(&b, "lid");
    assert_eq!(lid.material.as_deref(), Some("materials/m"));
    assert_eq!(lid.tint, None, "the tint is the first one's own");
    assert_eq!(inst(&d, 2), c);
    // Taken back, the entry that changes nothing goes.
    frame(&mut d, &[], false, |e| {
        e.prefab.as_mut().unwrap().overrides[0].material = None;
    });
    assert_eq!(inst(&d, 1).overrides.len(), 1);
    // Another prefab: what was changed in the parts of the old one goes.
    frame(&mut d, &[], false, |e| {
        *e.prefab.as_mut().unwrap() = trino_scene::PrefabInstance::new("prefabs/y");
    });
    assert_eq!(inst(&d, 1), trino_scene::PrefabInstance::new("prefabs/y"));
    assert_eq!(inst(&d, 2), c, "it was of that one already");
}

/// What a model has for its own parts goes to the entities with the same one.
#[test]
fn a_clip_goes_to_the_same_model() {
    let of = |name: &str, path: &str| {
        format!(
            r#"(name: "{name}", model: Some((path: "models/{path}", anim: Some((clip: "run", speed: 2.0)))))"#
        )
    };
    let start = [of("a", "x"), of("b", "x"), of("c", "y")];
    let start: Vec<&str> = start.iter().map(String::as_str).collect();
    let mut d = doc(&start);
    let model = |d: &Doc, i: usize| d.scene.entities[i].model.clone().unwrap();
    let clip = |d: &Doc, i: usize| model(d, i).anim.map(|a| (a.clip, a.speed));
    frame(&mut d, &[], false, |e| {
        e.model.as_mut().unwrap().anim.as_mut().unwrap().clip = "walk".into();
    });
    assert_eq!(clip(&d, 1), Some(("walk".into(), 2.0)));
    assert_eq!(clip(&d, 2), Some(("run".into(), 2.0)), "another skeleton");
    frame(&mut d, &[], false, |e| {
        let m = e.model.as_mut().unwrap();
        m.material = Some("materials/m".into());
        m.path = "models/y".into();
        m.anim = None;
    });
    for i in 0..3 {
        assert_eq!(model(&d, i).material.as_deref(), Some("materials/m"));
        assert_eq!(model(&d, i).path, "models/y");
    }
    assert_eq!(clip(&d, 1), None);
    assert!(clip(&d, 2).is_some(), "it had that mesh: its clip is of it");

    // The mesh shown given to all, without its clip: they lose their own.
    let mut d = doc(&start);
    frame(&mut d, &["model.path"], false, |_| {});
    assert_eq!(clip(&d, 1), Some(("run".into(), 2.0)));
    assert_eq!(
        (model(&d, 2).path.as_str(), clip(&d, 2)),
        ("models/x", None)
    );
    // A graph's state is of the graph as a clip is of the mesh.
    let of = |name: &str, graph: &str| {
        format!(
            r#"(name: "{name}", anim_graph: Some((graph: "anim/{graph}", state: "{graph}", params: {{"{graph}": 1.0}})))"#
        )
    };
    let start = [of("a", "x"), of("b", "x"), of("c", "y")];
    let start: Vec<&str> = start.iter().map(String::as_str).collect();
    let mut d = doc(&start);
    let graph = |d: &Doc, i: usize| d.scene.entities[i].anim_graph.clone().unwrap();
    frame(&mut d, &["anim_graph.graph"], false, |_| {});
    assert_eq!(graph(&d, 1), graph(&d, 0));
    let c = graph(&d, 2);
    assert_eq!((c.graph.as_str(), c.state), ("anim/x", None));
    assert!(c.params.is_empty());
}

/// A column of the platforms starts from what the entity has there.
#[test]
fn a_platform_edit_starts_from_what_each_has() {
    let mut d = doc(&[
        r#"(name: "a")"#,
        r#"(name: "b", platforms: (n64: Some((visible: Some(false)))))"#,
    ]);
    frame(&mut d, &[], false, |e| {
        e.platforms
            .get_mut(Target::N64Expanded)
            .replace(trino_scene::Variant {
                scale: Some([0.5; 3]),
                ..Default::default()
            });
    });
    let b = &d.scene.entities[1].platforms;
    let tier = b.own(Target::N64Expanded).unwrap();
    assert_eq!(
        (tier.scale, tier.visible),
        (Some([0.5; 3]), Some(false)),
        "hidden as on its console"
    );
    frame(&mut d, &["platforms"], false, |_| {});
    let [a, b] = [0, 1].map(|i| &d.scene.entities[i].platforms);
    assert_eq!(a, b, "all of them given");
}

const SCHEMA: &str = r#"(version: 1, kinds: [
    (kind: "patrol", fields: [
        (key: "speed", default: F32(1.5), min: 0.0, max: 9.0),
        (key: "stops", default: Structs([[(key: "wait", value: F32(4.0))]]), fields: [
            (key: "wait", default: F32(1.0))]),
        (key: "mode", default: Enum("walk"), options: ["walk", "run"]),
    ]),
    (kind: "door", fields: [(key: "speed", default: F32(3.0))]),
])"#;

fn schema() -> PropsSchema {
    PropsSchema::from_ron(SCHEMA).unwrap()
}

/// The marks and the reset: everything marked can be put back, and then
/// nothing is.
#[test]
fn what_is_not_the_default_is_marked_and_put_back() {
    let s = schema();
    let mut n = 0;
    for mut e in all_entities() {
        let marked = changed(&e, Some(&s));
        n += marked.len();
        let had = e.clone();
        reset(&mut e, Some(&s), &marked.into_iter().collect::<Vec<_>>());
        let left = changed(&e, Some(&s));
        assert!(left.is_empty(), "{}: {e:?}", e.name);
        // What names something has no default: it stays.
        assert_eq!(e.tags, had.tags);
        assert_eq!(
            e.model.map(|m| m.path),
            had.model.map(|m| m.path),
            "the mesh stays"
        );
        assert_eq!(e.prefab, had.prefab);
        assert_eq!(e.platforms, had.platforms);
    }
    assert!(n > 100, "{n}");

    // One field, and only it; a number is held to what its variant starts
    // with, the variant to what a new light is.
    let mut e =
        entity(r#"(name: "a", light: Some((kind: Spot(inner: 5.0, outer: 6.0), radius: 2.0)))"#);
    let marked = changed(&e, None);
    for path in ["light.kind.is", "light.kind.inner", "light.radius", "light"] {
        assert!(marked.contains(&At::of(path)), "{path}");
    }
    assert!(!marked.contains(&At::of("light.color")));
    reset(&mut e, None, &[At::of("light.kind.inner")]);
    let LightKindDef::Spot { inner, outer } = e.light.as_ref().unwrap().kind else {
        panic!("still a spot")
    };
    let LightKindDef::Spot { inner: new, .. } = LightKindDef::SPOT else {
        unreachable!()
    };
    assert_eq!((inner, outer), (new, 6.0));
    reset(&mut e, None, &[At::of("light")]);
    assert_eq!(e.light, Some(Default::default()));
    // So is a shape: another than a new collider's, with the numbers a new
    // one of it has.
    for (radius, other) in [(0.5, false), (0.7, true)] {
        let ron = format!(r#"(name: "a", collider: Some((shape: Sphere(radius: {radius}))))"#);
        let mut e = entity(&ron);
        let marked = changed(&e, None);
        assert!(marked.contains(&At::of("collider.shape.is")));
        let at = At::of("collider.shape.radius");
        assert_eq!(marked.contains(&at), other, "{radius}");
        reset(&mut e, None, &[at]);
        let shape = e.collider.unwrap().shape;
        assert_eq!(shape, trino_scene::ShapeDef::Sphere { radius: 0.5 });
    }
}

/// The default of a field of props is the schema's; without a schema there is
/// none, and no mark.
#[test]
fn the_schema_says_the_default_of_props() {
    let s = schema();
    let stop = |w: &str| format!(r#"[(key: "wait", value: F32({w}))]"#);
    let mut e = entity(&format!(
        r#"(name: "a", blocks: [
            (kind: "patrol", fields: [(key: "speed", value: F32(2.0)),
                (key: "stops", value: Structs([{}, {}])), (key: "mode", value: Enum("walk"))]),
            (kind: "patrol", fields: [(key: "speed", value: F32(1.5))]),
            (kind: "rope", fields: [(key: "speed", value: F32(2.0))]),
        ])"#,
        stop("1.0"),
        stop("7.0"),
    ));
    assert!(changed(&e, None).is_empty(), "no schema, no default");
    let marked = changed(&e, Some(&s));
    let fields = |nth| blocks::fields_at(blocks::block_at("patrol", nth));
    let stops = fields(0).field("stops");
    assert!(marked.contains(&fields(0).field("speed")));
    assert!(!marked.contains(&fields(0).field("mode")));
    assert!(!marked.contains(&fields(1).field("speed")));
    assert!(marked.contains(&stops), "two and not one");
    assert!(
        marked.contains(&stops.index(1).field("wait")),
        "a new one waits 1"
    );
    assert!(!marked.contains(&stops.index(0).field("wait")));
    assert!(marked.contains(&blocks::block_at("patrol", 0)));
    assert!(!marked.contains(&blocks::block_at("patrol", 1)));
    assert!(
        !marked.contains(&blocks::block_at("rope", 0)),
        "a kind it lacks"
    );

    reset(&mut e, Some(&s), &[stops.index(1).field("wait")]);
    let wait = |e: &Entity, i: usize| match e.block("patrol", 0).unwrap().get("stops") {
        Some(PropValue::Structs(l)) => l[i][0].value.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(wait(&e, 1), PropValue::F32(1.0));
    reset(&mut e, Some(&s), &[blocks::block_at("patrol", 0)]);
    let new = s.kind("patrol").unwrap().new_props();
    assert_eq!(e.block("patrol", 0), Some(&new), "the whole block");
    assert!(e.block("rope", 0).is_some());
}

/// What is done to a block is done to the same one of each, the nth of its
/// kind, and who lacks it is counted.
#[test]
fn a_block_edit_is_done_to_the_same_block_of_each() {
    let s = schema();
    let e = |kinds: &[(&str, i32)]| {
        let mut e = Entity::new("e");
        let with = |(k, n): &(&str, i32)| PropsComponent::new(*k).with("n", PropValue::I32(*n));
        e.set_blocks(kinds.iter().map(with).collect());
        e
    };
    let mut scene = Scene::new("t");
    scene.entities = vec![
        e(&[("patrol", 1), ("door", 2), ("patrol", 3)]),
        e(&[("door", 4), ("patrol", 5), ("patrol", 6)]),
        e(&[("rope", 7)]),
    ];
    let paths = vec![vec![0], vec![1], vec![2]];
    let shape = |s: &Scene| -> Vec<String> {
        let n = |p: &PropsComponent| match p.get("n") {
            Some(PropValue::I32(n)) => n.to_string(),
            _ => "-".into(),
        };
        let one = |e: &Entity| {
            let all = e.blocks().map(|p| format!("{}{}", p.kind, n(p)));
            all.collect::<Vec<_>>().join(" ")
        };
        s.entities.iter().map(one).collect()
    };
    let done = |edit: BlockEdit| {
        let mut s2 = scene.clone();
        let left = edit.apply_all(&mut s2, &paths, Some(&s));
        (left, shape(&s2))
    };
    let patrol = |nth| Which::new("patrol", nth);
    let door = Which::new("door", 0);
    assert_eq!(
        done(BlockEdit::Remove(patrol(1))),
        (
            1,
            vec![
                "patrol1 door2".into(),
                "door4 patrol5".into(),
                "rope7".into()
            ]
        )
    );
    // The second is as this leaves the first one already.
    assert_eq!(
        done(BlockEdit::Swap(patrol(0), door.clone())),
        (
            2,
            vec![
                "door2 patrol1 patrol3".into(),
                "door4 patrol5 patrol6".into(),
                "rope7".into()
            ]
        )
    );
    assert_eq!(
        done(BlockEdit::Add(PropsComponent::new("rope"))),
        (
            1,
            vec![
                "patrol1 door2 patrol3 rope-".into(),
                "door4 patrol5 patrol6 rope-".into(),
                "rope7".into()
            ]
        )
    );
    let (left, after) = done(BlockEdit::Kind(door, "patrol".into()));
    assert_eq!(left, 1);
    assert_eq!(after[1], "patrol- patrol5 patrol6");
}

/// The values of a component as text, and onto the same component of others;
/// another one says why not.
#[test]
fn values_are_copied_and_pasted_by_kind() {
    let s = schema();
    let mut d = doc(&FULL);
    d.scene.entities.push(Entity::new("c"));
    let paths = vec![vec![1], vec![2]];
    let from = d.scene.entities[0].clone();
    for (key, _) in components(&from).into_iter().filter(|(_, has)| *has) {
        let part = Part::Component(key.to_string());
        let text = copy(&from, &part).unwrap();
        assert!(ron::from_str::<Entity>(&text).is_err(), "{key}: no entity");
        assert!(!text.contains('\r'), "{key}: the same text on every system");
        let p = paste(&mut d.scene, &paths, &part, &text, None).unwrap();
        assert_eq!((p.done, p.left), (1, 1), "{key}");
    }
    let mut to = d.scene.entities[1].clone();
    let mut left = Vec::new();
    differ(&from, &to, &mut |at| left.push(at));
    for at in [
        "sprite",
        "model",
        "collider",
        "light",
        "vis",
        "shadow",
        "anim_graph",
        "outline",
    ] {
        assert!(!left.contains(&At::of(at)), "{at} came whole");
    }
    assert!(
        left.contains(&At::of("transform.pos")),
        "not a component copied"
    );
    to.light = None;
    assert!(copy(&to, &Part::Component("light".into())).is_err());

    let light = copy(&from, &Part::Component("light".into())).unwrap();
    let why = |d: &mut Doc, part: Part, text: &str| {
        let before = d.scene.clone();
        let e = paste(&mut d.scene, &paths, &part, text, Some(&s)).unwrap_err();
        assert_eq!(d.scene, before, "refused: nothing changes");
        e
    };
    assert_eq!(
        why(&mut d, Part::Component("collider".into()), &light),
        "the clipboard has the values of light, and this is collider"
    );
    let block = Part::Block(Which::new("patrol", 0));
    let door = PropsComponent::new("door").with("speed", PropValue::F32(2.0));
    let mut e = Entity::new("d");
    e.set_blocks(vec![door]);
    let text = copy(&e, &Part::Block(Which::new("door", 0))).unwrap();
    assert_eq!(
        why(&mut d, block.clone(), &text),
        "the clipboard has the values of props `door`, and this is props `patrol`"
    );
    assert!(why(&mut d, block.clone(), "hello").contains("has no values"));
    let whole = ron::to_string(&from).unwrap();
    assert!(why(&mut d, block.clone(), &whole).contains("has no values"));

    // Its fields, less the ones the schema refuses; one that is off stays so.
    let given = PropsComponent::new("patrol")
        .with("speed", PropValue::F32(2.0))
        .with("mode", PropValue::Enum("swim".into()));
    let mut e = Entity::new("p");
    e.set_blocks(vec![given]);
    let text = copy(&e, &block).unwrap();
    let mut mine = PropsComponent::new("patrol")
        .with("speed", PropValue::F32(9.0))
        .with("mode", PropValue::Enum("run".into()));
    mine.enabled = false;
    d.scene.entities[2].set_blocks(vec![mine]);
    let p = paste(&mut d.scene, &paths, &block, &text, Some(&s)).unwrap();
    assert_eq!(
        (p.done, p.left, p.refused.as_slice()),
        (1, 1, &["mode".to_string()][..])
    );
    assert!(p.says(&block).contains("the schema refuses mode"));
    let got = d.scene.entities[2].block("patrol", 0).unwrap();
    assert_eq!(got.get("speed"), Some(&PropValue::F32(2.0)));
    assert_eq!(got.get("mode"), Some(&PropValue::Enum("run".into())));
    assert!(!got.enabled);
}

/// Every row of the Inspector is of a field there is: a path mistyped would
/// show no mark and give nothing.
#[test]
fn every_row_of_the_inspector_is_a_field() {
    let mut known = BTreeSet::new();
    let bare = Entity::new("n");
    let point = entity(r#"(name: "p", light: Some((radius: 1.0)))"#);
    let mut kinds = vec![entity(FULL[0]), entity(FULL[1]), point];
    for (shape, vis) in [
        (
            "Sphere(radius: 1.0)",
            r#"Portal(size: (1.0, 2.0, 3.0), a: "x", b: "y")"#,
        ),
        (
            "Sphere(radius: 2.0)",
            r#"Portal(size: (3.0, 1.0, 2.0), a: "z", b: "w")"#,
        ),
        (
            "Capsule(radius: 1.0, height: 2.0)",
            "Cell(size: (1.0, 2.0, 3.0))",
        ),
        (
            "Capsule(radius: 2.0, height: 3.0)",
            "Cell(size: (1.0, 2.0, 3.0))",
        ),
        (
            "Ramp(size: (1.0, 2.0, 3.0), dir: PosX)",
            "Cell(size: (1.0, 2.0, 3.0))",
        ),
        (
            "Ramp(size: (2.0, 3.0, 4.0), dir: PosZ)",
            "Cell(size: (1.0, 2.0, 3.0))",
        ),
        (r#"Mesh("models/a")"#, "Cell(size: (1.0, 2.0, 3.0))"),
        (r#"Mesh("models/b")"#, "Cell(size: (1.0, 2.0, 3.0))"),
    ] {
        kinds.push(entity(&format!(
            r#"(name: "k", collider: Some((shape: {shape})), vis: Some({vis}))"#
        )));
    }
    for a in kinds.iter().chain([&bare]) {
        for b in &kinds {
            differ(a, b, &mut |at| {
                known.insert(at);
            });
        }
    }
    // (A container none of these finds different by itself.)
    for path in ["light.shadow.has", "model.anim.clip", "transform"] {
        known.insert(At::of(path));
    }
    let mut rows = 0;
    for source in [
        include_str!("../panels/inspector.rs"),
        include_str!("../panels/platforms.rs"),
    ] {
        for part in source.split(".row(\"").skip(1) {
            let path = part.split('"').next().unwrap();
            if path.is_empty() {
                continue;
            }
            rows += 1;
            let at = At::of(path);
            assert!(
                known.contains(&at) || known.contains(&at.has()),
                "no field is called `{path}`"
            );
        }
    }
    assert!(rows > 50, "{rows} rows");
}
#[test]
fn another_kind_keeps_the_values_that_fit() {
    let schema = PropsSchema::from_ron(
        r#"(version: 1, kinds: [(kind: "b", fields: [
            (key: "speed", default: F32(1.0)),
            (key: "size", default: I32(2)),
            (key: "new", default: Bool(true)),
        ])])"#,
    )
    .unwrap();
    let mut old = PropsComponent::new("a")
        .with("speed", PropValue::F32(7.0))
        .with("size", PropValue::F32(7.0))
        .with("gone", PropValue::Bool(true));
    old.enabled = false;
    let mut new = with_kind(&old, None, schema.kind("b").unwrap());
    assert!(!std::mem::replace(&mut new.enabled, true), "still off");
    assert_eq!(
        new,
        PropsComponent::new("b")
            .with("speed", PropValue::F32(7.0))
            .with("size", PropValue::I32(2))
            .with("new", PropValue::Bool(true))
    );
}

/// A name the other kind has no option for, a number out of its range and
/// a reference to a block of another kind mean nothing there.
#[test]
fn another_kind_takes_no_value_that_means_something_else() {
    let kind = |name: &str, options: &str, door: &str, max: f32| {
        format!(
            r#"(kind: "{name}", fields: [
                (key: "mode", default: Enum("walk"), options: [{options}]),
                (key: "opens", default: Block((entity: "")), block: "{door}"),
                (key: "steps", default: Structs([]), fields: [
                    (key: "to", default: Block((entity: "")), block: "{door}")]),
                (key: "speed", default: F32(1.0), max: {max:?}),
            ])"#
        )
    };
    let schema = PropsSchema::from_ron(&format!(
        r#"(version: 1, kinds: [{}, {}, {}, (kind: "door", fields: []), (kind: "bell", fields: [])])"#,
        kind("a", r#""walk", "run""#, "door", 9.0),
        kind("like", r#""run", "walk""#, "door", 9.0),
        kind("other", r#""walk", "swim""#, "bell", 5.0),
    ))
    .unwrap();
    let at = BlockRef {
        entity: "gate".into(),
        nth: 1,
    };
    let to = PropField::new("to", PropValue::Block(at.clone()));
    let old = PropsComponent::new("a")
        .with("mode", PropValue::Enum("run".into()))
        .with("opens", PropValue::Block(at))
        .with("steps", PropValue::Structs(vec![vec![to]]))
        .with("speed", PropValue::F32(7.0));
    let as_kind = |k: &str| with_kind(&old, schema.kind("a"), schema.kind(k).unwrap());
    assert_eq!(as_kind("like").fields, old.fields);
    let other = schema.kind("other").unwrap();
    assert_eq!(as_kind("other"), other.new_props());
}
