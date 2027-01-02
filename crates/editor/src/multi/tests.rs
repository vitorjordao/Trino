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
fn frame(d: &mut Doc, said: &[&str], moved: bool, edit: impl FnOnce(&mut Entity)) -> Done {
    let said = said.iter().map(|p| At::of(p)).collect();
    asked(d, edit, |e| (e.said, e.moved) = (said, moved))
}

/// [`frame`], and what else was asked for in it.
fn asked(d: &mut Doc, edit: impl FnOnce(&mut Entity), ask: impl FnOnce(&mut Edit)) -> Done {
    let was = alone(&mut d.scene, &[0]).unwrap();
    edit(&mut d.scene.entities[0]);
    let mut all = Edit::of(was);
    ask(&mut all);
    all.apply(d, Some(&schema()))
}

/// Two entities with everything an entity can have, all of it different, in
/// the variants of `one`.
const FULL: [&str; 2] = [
    r##"(name: "a", transform: (pos: (1.0, 2.0, 3.0), rot: (4.0, 5.0, 6.0), scale: (7.0, 8.0, 9.0)),
        visible: false, tags: ["x", "y"],
        sprite: Some((path: "sprites/a", flip_x: true, flip_y: false, tint: (1, 2, 3, 4))),
        model: Some((path: "models/a", material: Some("materials/a"), tint: Some((1, 2, 3, 4)),
            anim: Some((clip: "run", speed: 2.0)), lod: [(distance: 5.0, path: Some("models/c"))],
            palette: [(slot: 1, color: Rgb((1, 2, 3)))],
            palette_tint: [(tint: "walls", color: "#102030")], materials: ["materials/a", ""])),
        collider: Some((shape: Box(size: (1.0, 2.0, 3.0)), offset: (1.0, 0.0, 0.0), trigger: true)),
        prefab: Some((path: "prefabs/a", overrides: [
            (target: "x", visible: Some(false), material: Some("materials/a"))])),
        sound: Some((path: "sounds/a", radius: 3.0, volume: 0.5)),
        vis: Some(Cell(size: (1.0, 2.0, 3.0), groups: ["g"])),
        shadow: Some((cast: Blob, radius: 0.7, receive: true)),
        glow: Some((radius: 2.0, color: (1, 2, 3, 4), mode: Always)),
        light: Some((kind: Spot(inner: 10.0, outer: 20.0), color: (1, 2, 3), intensity: 2.0,
            radius: 3.0, shadow: Some((strength: 0.5, bias: 0.1, softness: 3, near: 0.2)))),
        particles: Some((effect: "particles/a", playing: false)),
        camera: Some((fov: 40.0, near: 0.1, far: Some(20.0))),
        character: Some((height: 1.0, radius: 0.2, max_slope_deg: 30.0, step_height: 0.1)),
        outline: Some((color: (1, 2, 3), radius: 2.0, pixels: 3.0)),
        anim_graph: Some((graph: "anim/a", state: "s", params: {"p": 1.0}, root_motion: false)),
        props: Some((kind: "k", enabled: false, fields: [(key: "n", value: I32(1)),
            (key: "l", value: F32s([1.0, 2.0]))])),
        decal: Some((material: "materials/a", size: (2.0, 2.0, 2.0), angle: 30.0, fade: 0.1,
            order: 1, on: ["x"], rect: (0.0, 0.0, 0.5, 0.5))),
        foliage: Some((rules: "foliage/a", area: Box((1.0, 2.0, 3.0)), density: 0.5, seed: Some(4))),
        platforms: (n64: Some((scale: Some((0.5, 0.5, 0.5))))))"##,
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
        particles: Some((effect: "particles/b", playing: true)),
        camera: Some((fov: 50.0, near: 0.2)),
        character: Some((height: 1.1, radius: 0.3, max_slope_deg: 31.0, step_height: 0.2)),
        outline: Some((color: (4, 5, 6), radius: 3.0, pixels: 4.0)),
        anim_graph: Some((graph: "anim/b", params: {"p": 2.0}, root_motion: true)),
        props: Some((kind: "k", enabled: true, fields: [(key: "n", value: I32(2)),
            (key: "l", value: F32s([3.0, 4.0]))])),
        decal: Some((material: "materials/b", size: (3.0, 3.0, 3.0), angle: 40.0, fade: 0.2,
            order: 2, on: ["y"], rect: (0.5, 0.5, 1.0, 1.0))),
        foliage: Some((rules: "foliage/b", area: Box((4.0, 5.0, 6.0)), density: 0.7, seed: Some(9))),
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

/// A Web variant that says what the PC's says is still written: it keeps the
/// Web as it is when the PC's changes (found by the street of issue #361).
#[test]
fn a_variant_equal_to_its_fallback_is_written_and_taken_back() {
    let with = |platforms: &str| entity(&format!("(name: \"a\", platforms: ({platforms}))"));
    let none = with("");
    let pc = with("pc: Some((disabled: true))");
    let both = with("pc: Some((disabled: true)), web: Some((disabled: true))");
    let other = with("pc: Some((disabled: true)), web: Some((visible: Some(false)))");
    let all = [&none, &pc, &both, &other];
    for was in all {
        for now in all {
            let mut to = was.clone();
            write(was, now, &mut to, &[]);
            assert_eq!(&to, now, "{:?}", was.platforms);
            let mut said = Vec::new();
            differ(was, now, &mut |at| said.push(at));
            assert_eq!(said.is_empty(), was == now);
            let mut to = now.clone();
            write(was, was, &mut to, &said);
            assert_eq!(&to, was, "given back over {:?}", now.platforms);
        }
    }
}

/// An entity with a list, a block, a slot and a platform of every kind, for
/// the edits of [`edits`].
const RICH: &str = r#"(name: "r", transform: (pos: (1.0, 2.0, 3.0), rot: (4.0, 5.0, 6.0),
        quat: (0.0, 0.70710677, 0.0, 0.70710677), scale: (7.0, 8.0, 9.0)),
    tags: ["b", "a", "c"],
    model: Some((path: "models/a", material: Some("materials/a"), tint: Some((1, 2, 3, 4)),
        anim: Some((clip: "run", speed: 2.0)), lod: [(distance: 5.0, path: Some("models/c")),
        (distance: 9.0, path: Some("models/d"))],
        palette: [(slot: 2, color: Rgb((1, 2, 3))), (slot: 1, color: Rgb((4, 5, 6)))],
        materials: ["materials/a", "materials/b", ""])),
    collider: Some((shape: Box(size: (1.0, 2.0, 3.0)))),
    prefab: Some((path: "prefabs/a", overrides: [
        (target: "lid", tint: Some((1, 2, 3, 4)), props: [(key: "n", value: I32(1)),
            (key: "m", value: I32(2))],
            transform: (pos: (0.0, 10.0, 0.0), rot: (1.0, 2.0, 3.0)),
            model: Some(Replace((path: "models/z"))), light: Some(Remove), removed: true,
            added: [(name: "own")]),
        (target: "leg", visible: Some(false), blocks: [
            (kind: "k", nth: 1, enabled: true, fields: [(key: "n", value: I32(1))])]),
    ])),
    vis: Some(Cell(size: (1.0, 2.0, 3.0), groups: ["g", "f"])),
    light: Some((kind: Spot(inner: 10.0, outer: 20.0), radius: 3.0)),
    sound: Some((path: "sounds/a", radius: 3.0)),
    particles: Some((effect: "particles/a", playing: false)),
    camera: Some((fov: 40.0, near: 0.1, far: Some(20.0))),
    anim_graph: Some((graph: "anim/a", state: "s", params: {"p": 1.0, "q": 0.0})),
    props: Some((kind: "k", fields: [(key: "n", value: I32(1)), (key: "l", value: I32s([1, 2, 3])),
        (key: "f", value: Flags(["x", "y"])), (key: "t", value: Texts(["one", "two"])),
        (key: "s", value: Structs([[(key: "w", value: F32(1.0)), (key: "v", value: F32(2.0))],
            [(key: "w", value: F32(3.0))]])), (key: "v", value: Vec3((1.0, 2.0, 3.0)))])),
    platforms: (n64: Some((disabled: true, scale: Some((0.5, 0.6, 0.7)))),
        web: Some((material: Some("materials/w")))))"#;

/// An edit of the smallest thing there is, and what it is of.
type Leaf = (&'static str, fn(&mut Entity));

/// One edit of each kind of leaf of [`RICH`]. Two that are of the same thing,
/// or of a thing and what is in it, have paths one of which starts the other.
fn edits() -> Vec<Leaf> {
    fn model(e: &mut Entity) -> &mut ModelComponent {
        e.model.as_mut().unwrap()
    }
    fn part(e: &mut Entity, i: usize) -> &mut trino_scene::Override {
        &mut e.prefab.as_mut().unwrap().overrides[i]
    }
    fn prop<'a>(e: &'a mut Entity, key: &str) -> &'a mut PropValue {
        let fields = &mut e.props.as_mut().unwrap().fields;
        &mut fields.iter_mut().find(|f| f.key == key).unwrap().value
    }
    fn list(e: &mut Entity) -> &mut Vec<i32> {
        match prop(e, "l") {
            PropValue::I32s(l) => l,
            other => panic!("{other:?}"),
        }
    }
    fn n64(e: &mut Entity) -> &mut trino_scene::Variant {
        e.platforms.get_mut(Target::N64).as_mut().unwrap()
    }
    vec![
        ("pos.0", |e| e.transform.pos[0] = 90.0),
        ("pos.2", |e| e.transform.pos[2] = 91.0),
        ("scale.1", |e| e.transform.scale[1] = 92.0),
        ("visible", |e| e.visible = !e.visible),
        ("tags.new", |e| e.tags.push("new".into())),
        ("tags.a", |e| e.tags.retain(|t| t != "a")),
        ("model.material", |e| model(e).material = None),
        ("model.tint", |e| model(e).tint = Some([9; 4])),
        ("model.anim.speed", |e| {
            model(e).anim.as_mut().unwrap().speed = 3.0
        }),
        ("model.lod.0", |e| model(e).lod[0].distance = 6.0),
        ("model.lod.1", |e| model(e).lod[1].distance = 8.0),
        ("model.palette.1", |e| {
            model(e).palette.retain(|d| d.slot != 1);
        }),
        ("model.palette.2", |e| {
            let color = trino_scene::SlotColor::Rgb([9; 3]);
            let slots = &mut model(e).palette;
            slots.iter_mut().find(|d| d.slot == 2).unwrap().color = color;
        }),
        ("model.materials.0", |e| {
            model(e).materials[0] = String::new()
        }),
        ("model.materials.1", |e| {
            model(e).materials[1] = "materials/z".into()
        }),
        ("model.materials.2", |e| {
            model(e).materials[2] = "materials/y".into()
        }),
        ("collider.shape", |e| {
            let ShapeDef::Box { size } = &mut e.collider.as_mut().unwrap().shape else {
                panic!()
            };
            size[1] = 93.0;
        }),
        ("collider.trigger", |e| {
            e.collider.as_mut().unwrap().trigger = true
        }),
        ("prefab.lid.pos.0", |e| {
            part(e, 0).transform.pos.as_mut().unwrap()[0] = 5.0;
        }),
        ("prefab.lid.pos.1", |e| {
            part(e, 0).transform.pos.as_mut().unwrap()[1] = 6.0;
        }),
        ("prefab.lid.rot.0", |e| {
            part(e, 0).transform.rot.as_mut().unwrap()[0] = 7.0;
        }),
        ("prefab.lid.rot.2", |e| {
            part(e, 0).transform.rot.as_mut().unwrap()[2] = 8.0;
        }),
        ("prefab.lid.scale", |e| {
            part(e, 0).transform.scale = Some([2.0; 3])
        }),
        ("prefab.lid.tint", |e| part(e, 0).tint = None),
        ("prefab.lid.model", |e| {
            part(e, 0).model = Some(trino_scene::Swap::Remove)
        }),
        ("prefab.lid.light", |e| part(e, 0).light = None),
        ("prefab.lid.removed", |e| part(e, 0).removed = false),
        ("prefab.lid.added", |e| {
            part(e, 0).added.push(Entity::new("more"))
        }),
        ("prefab.lid.n", |e| {
            part(e, 0).props[0].value = PropValue::I32(9)
        }),
        ("prefab.leg.n", |e| {
            part(e, 1).blocks[0].fields[0].value = PropValue::I32(8);
        }),
        ("prefab.leg.enabled", |e| {
            part(e, 1).blocks[0].enabled = Some(false)
        }),
        ("prefab.leg.shadow", |e| {
            part(e, 1).shadow = Some(Default::default())
        }),
        ("vis.size.0", |e| {
            let Some(VisComponent::Cell { size, .. }) = &mut e.vis else {
                panic!()
            };
            size[0] = 94.0;
        }),
        ("vis.groups", |e| {
            let Some(VisComponent::Cell { groups, .. }) = &mut e.vis else {
                panic!()
            };
            groups.remove(0);
        }),
        ("light.radius", |e| e.light.as_mut().unwrap().radius = 95.0),
        ("light.kind.outer", |e| {
            let LightKindDef::Spot { outer, .. } = &mut e.light.as_mut().unwrap().kind else {
                panic!()
            };
            *outer = 80.0;
        }),
        ("particles.effect", |e| {
            e.particles.as_mut().unwrap().effect = "particles/z".into()
        }),
        ("particles.playing", |e| {
            e.particles.as_mut().unwrap().playing = true
        }),
        ("camera.fov", |e| e.camera.as_mut().unwrap().fov = 91.0),
        ("camera.near", |e| e.camera.as_mut().unwrap().near = 0.9),
        ("camera.far", |e| e.camera.as_mut().unwrap().far = None),
        ("sound", |e| e.sound = None),
        ("glow", |e| e.glow = Some(Default::default())),
        ("anim_graph.state", |e| {
            e.anim_graph.as_mut().unwrap().state = None
        }),
        ("anim_graph.params.q", |e| {
            let params = &mut e.anim_graph.as_mut().unwrap().params;
            params.insert("q".into(), 1.0);
        }),
        ("props.n", |e| *prop(e, "n") = PropValue::I32(7)),
        ("props.l.0", |e| list(e)[0] = 70),
        ("props.l.2", |e| list(e)[2] = 71),
        ("props.f.y", |e| {
            let PropValue::Flags(f) = prop(e, "f") else {
                panic!()
            };
            f.retain(|f| f != "y");
        }),
        ("props.t.1", |e| {
            let PropValue::Texts(t) = prop(e, "t") else {
                panic!()
            };
            t[1] = "hello".into();
        }),
        ("props.s.0.w", |e| {
            let PropValue::Structs(s) = prop(e, "s") else {
                panic!()
            };
            s[0][0].value = PropValue::F32(72.0);
        }),
        ("props.v.1", |e| {
            let PropValue::Vec3(v) = prop(e, "v") else {
                panic!()
            };
            v[1] = 73.0;
        }),
        ("props.enabled", |e| {
            e.props.as_mut().unwrap().enabled = false
        }),
        ("platforms.n64.disabled", |e| n64(e).disabled = false),
        ("platforms.n64.model", |e| {
            n64(e).model = Some("models/low".into())
        }),
        ("platforms.n64.scale.1", |e| {
            n64(e).scale.as_mut().unwrap()[1] = 0.9;
        }),
        ("platforms.n3ds", |e| {
            *e.platforms.get_mut(Target::N3ds) = Some(trino_scene::Variant {
                visible: Some(false),
                ..Default::default()
            });
        }),
    ]
}

/// The rule: an edit gives what changed and nothing beside it. To an entity
/// that is this one but for another field, it does what it did to this one,
/// and the other field stays: in the lists, the slots, the overrides and the
/// platforms too, and in the order each thing was in.
#[test]
fn an_edit_gives_what_changed_and_nothing_beside_it() {
    let was = entity(RICH);
    let all = edits();
    let mut pairs = 0;
    for (i, (this, edit)) in all.iter().enumerate() {
        let mut now = was.clone();
        edit(&mut now);
        assert_ne!(now, was, "{this} is an edit");
        for (other, had) in all
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(_, o)| o)
        {
            assert!(
                !this.starts_with(&format!("{other}.")),
                "{this} is of {other}"
            );
            let mut to = was.clone();
            had(&mut to);
            let mut want = to.clone();
            edit(&mut want);
            write(&was, &now, &mut to, &[]);
            assert_eq!(to, want, "{this}, with another {other}");
            pairs += 1;
        }
    }
    assert!(pairs > 2000, "{pairs}");
}

/// The same of any entity: nothing of it changes that did not change in the
/// one edited, and no component of it comes or goes.
#[test]
fn an_edit_changes_nothing_else_of_any_entity() {
    let marks = |a: &Entity, b: &Entity| {
        let mut all = BTreeSet::new();
        differ(a, b, &mut |at| _ = all.insert(at));
        differ(b, a, &mut |at| _ = all.insert(at));
        all
    };
    let was = entity(RICH);
    let (mut reached, mut seen) = (0, 0);
    for (this, edit) in edits() {
        let mut now = was.clone();
        edit(&mut now);
        let changed = marks(&was, &now);
        for to in all_entities() {
            let mut after = to.clone();
            write(&was, &now, &mut after, &[]);
            let beside: Vec<_> = marks(&to, &after).difference(&changed).copied().collect();
            assert!(beside.is_empty(), "{this} on {}: {after:?}", to.name);
            let have = |e: &Entity| components(e).map(|(_, has)| has);
            if !["sound", "glow"].contains(&this) {
                assert_eq!(have(&after), have(&to), "{this} on {}", to.name);
            }
            reached += usize::from(after != to);
            seen += 1;
        }
    }
    assert!(reached > 100 && seen > 2000, "{reached} of {seen}");
}

/// A row that says that they differ can be settled: the value shown given to
/// all is all's, and it is marked no more.
#[test]
fn what_is_marked_can_be_given() {
    let all = all_entities();
    // (Where a thing is not for the entity: a graph is of a mesh, an outline
    // around one. `Edit::apply` says how many stayed as they were.)
    let mut not_theirs = BTreeSet::from([At::of("outline.has")]);
    let graph = |g: &str| entity(&format!(r#"(name: "g", anim_graph: Some({g}))"#));
    for g in [
        r#"(graph: "anim/b", root_motion: false)"#,
        r#"(graph: "anim/a", state: "s", params: {"p": 1.0})"#,
    ] {
        let a = graph(r#"(graph: "anim/a", params: {"p": 2.0})"#);
        differ(&a, &graph(g), &mut |at| _ = not_theirs.insert(at));
    }
    not_theirs.insert(At::of("anim_graph.has"));
    // (Paint is over one mesh's vertices.)
    not_theirs.insert(At::of("paint"));
    let mut seen = 0;
    for (i, a) in all.iter().enumerate() {
        for step in [1, 7, 31] {
            let b = &all[(i + step) % all.len()];
            let mut marked = Vec::new();
            differ(a, b, &mut |at| marked.push(at));
            let same_mesh = a.model.as_ref().map(|m| &m.path) == b.model.as_ref().map(|m| &m.path);
            for at in marked {
                let mut to = b.clone();
                write(a, a, &mut to, &[at]);
                let mut left = false;
                differ(a, &to, &mut |still| left |= still == at);
                let excused = !same_mesh && not_theirs.contains(&at);
                assert!(
                    !left || excused,
                    "{} of {} on {}",
                    called(at),
                    a.name,
                    b.name
                );
                seen += 1;
            }
        }
    }
    assert!(seen > 500, "{seen}");
}

/// The rows of the Inspector whose field has a default are the ones that can
/// be put back when the others have another value: the rest name something.
#[test]
fn a_reset_is_offered_where_it_does_something() {
    let mut kinds: Vec<Entity> = FULL.iter().map(|e| entity(e)).collect();
    let more = [
        r#"(name: "k", collider: Some((shape: Sphere(radius: 3.0), trigger: true)),
            vis: Some(Portal(size: (1.0, 2.0, 3.0), a: "x", b: "y")))"#,
        r#"(name: "k", collider: Some((shape: Capsule(radius: 3.0, height: 4.0))))"#,
        r#"(name: "k", collider: Some((shape: Ramp(size: (3.0, 3.0, 3.0), dir: NegZ))))"#,
        r#"(name: "k", collider: Some((shape: Mesh("models/a"))))"#,
        r#"(name: "k", foliage: Some((rules: "foliage/a", area: Mesh("models/a"))))"#,
        r#"(name: "k", foliage: Some((rules: "foliage/a",
            area: Map(file: "a.png", size: (3.0, 4.0)))))"#,
        r#"(name: "k", vis: Some(Cell(size: (1.0, 2.0, 3.0), exterior: true,
            environment: Some((ambient: 0.5)))))"#,
        r#"(name: "k", vis: Some(Portal(size: (1.0, 2.0, 3.0), a: "x", b: "y", open: false,
            preload: 1.0, limit: 1.0, stand_in: true)))"#,
    ];
    kinds.extend(more.iter().map(|e| entity(e)));
    let mut wrong = Vec::new();
    // (A row of `transform` is one of its three.)
    let mut rows = rows_of_the_inspector();
    rows.retain(|p| p != "transform");
    rows.extend(["vis.a", "vis.b"].map(String::from));
    for path in rows {
        let at = At::of(&path);
        let does = kinds.iter().any(|e| {
            let mut to = e.clone();
            reset(&mut to, None, &[at]);
            to != *e
        });
        if has_default(at) != does {
            wrong.push(path);
        }
    }
    assert_eq!(wrong, [""; 0]);
}

/// Tags, flags and groups keep the order each entity has them in, whatever
/// else is edited.
#[test]
fn an_edit_puts_no_list_of_names_in_order() {
    let groups = |l: &str| format!("vis: Some(Cell(size: (1.0, 1.0, 1.0), groups: [{l}]))");
    let flags =
        |l: &str| format!(r#"props: Some((kind: "k", fields: [(key: "f", value: Flags([{l}]))]))"#);
    let of = |l: &str| format!(r#"(name: "e", tags: [{l}], {}, {})"#, groups(l), flags(l));
    let (a, b) = (of(r#""x", "y""#), of(r#""y", "x""#));
    let mut d = doc(&[&a, &b]);
    let b = d.scene.entities[1].clone();
    frame(&mut d, &["transform.pos.0"], false, |e| {
        e.transform.pos[0] = 4.0
    });
    let mut want = b.clone();
    want.transform.pos[0] = 4.0;
    assert_eq!(d.scene.entities[1], want);
    frame(&mut d, &[], false, |e| e.tags.push("z".into()));
    assert_eq!(d.scene.entities[1].tags, ["y", "x", "z"]);
}

/// The slot of one submesh put back to "same as Material" is that one in the
/// others: the last thing the list said for the edited one, or not.
#[test]
fn a_material_of_a_submesh_is_edited_alone() {
    let of = |l: &str| format!(r#"(name: "e", model: Some((path: "models/a", materials: [{l}])))"#);
    let m = r#""materials/m""#;
    let n = r#""materials/n""#;
    let all = [
        of(&format!(r#"{m}, """#)),
        of(&format!("{m}, {n}")),
        of(&format!(r#"{m}, """#)),
        of(""),
    ];
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    let slots = |d: &Doc| -> Vec<Vec<String>> {
        let models = d.scene.entities.iter().map(|e| e.model.as_ref().unwrap());
        models.map(|m| m.materials.clone()).collect()
    };
    let mut d = doc(&all);
    let set = |e: &mut Entity, i: usize, to: &str| {
        crate::dress::set_slot(&mut e.model.as_mut().unwrap().materials, i, 2, to);
    };
    frame(&mut d, &[], false, |e| set(e, 0, ""));
    assert_eq!(slots(&d), [vec![], vec!["", "materials/n"], vec![], vec![]]);
    frame(&mut d, &[], false, |e| set(e, 1, "materials/z"));
    let z = vec!["", "materials/z"];
    assert_eq!(slots(&d), [z.clone(), z.clone(), z.clone(), z]);
}

/// A slot recolored in one goes to the others in its place: the file has them
/// in order, whoever wrote it.
#[test]
fn a_slot_of_a_palette_is_in_its_place() {
    let of = |l: &str| format!(r#"(name: "e", model: Some((path: "models/a", palette: [{l}])))"#);
    let slot = |n: u8, c: u8| format!("(slot: {n}, color: Rgb(({c}, 0, 0)))");
    let all = [
        of(&[slot(1, 1), slot(3, 3)].join(", ")),
        of(&[slot(1, 7), slot(4, 7)].join(", ")),
    ];
    let mut d = doc(&[&all[0], &all[1]]);
    let color = trino_scene::SlotColor::Rgb([2, 0, 0]);
    let two = trino_scene::SlotColorDef { slot: 2, color };
    frame(&mut d, &[], false, |e| {
        e.model.as_mut().unwrap().palette.insert(1, two);
    });
    let palette = d.scene.entities[1].model.clone().unwrap().palette;
    let slots: Vec<u8> = palette.iter().map(|d| d.slot).collect();
    assert_eq!(slots, [1, 2, 4]);
}

/// "Reset" is of each entity: what names something stays its own, one that
/// lacks the component gets none, and it reaches the others when the one shown
/// is at its default already.
#[test]
fn a_reset_puts_each_back_to_its_own_defaults() {
    let mut d = doc(&[
        r#"(name: "a", model: Some((path: "models/crate", tint: Some((1, 2, 3, 4)))),
            sound: Some((path: "sounds/beep", radius: 2.0)), light: Some((radius: 2.0)),
            particles: Some((effect: "particles/a", playing: false)),
            camera: Some((fov: 40.0, near: 0.1, far: Some(20.0))),
            props: Some((kind: "patrol", fields: [(key: "speed", value: F32(4.0))])))"#,
        r#"(name: "b", model: Some((path: "models/robot", tint: Some((5, 6, 7, 8)))),
            sound: Some((path: "sounds/jump", radius: 3.0)),
            props: Some((kind: "patrol", fields: [(key: "speed", value: F32(5.0))])))"#,
        r#"(name: "c")"#,
    ]);
    let block = blocks::block_at("patrol", 0);
    let paths = ["model", "sound", "light", "particles", "camera"].map(At::of);
    asked(
        &mut d,
        |_| {},
        |e| {
            e.reset = paths.to_vec();
            e.reset.push(block);
        },
    );
    let [a, b, c] = [0, 1, 2].map(|i| d.scene.entities[i].clone());
    for (e, mesh, sound) in [
        (&a, "models/crate", "sounds/beep"),
        (&b, "models/robot", "sounds/jump"),
    ] {
        assert_eq!(e.model, Some(ModelComponent::new(mesh)));
        assert_eq!(e.sound, Some(SoundComponent::new(sound)));
        assert_eq!(
            e.block("patrol", 0).unwrap().get("speed"),
            Some(&PropValue::F32(1.5))
        );
    }
    assert_eq!(a.light, Some(LightComponent::default()));
    let effect = trino_scene::ParticlesComponent::new("particles/a");
    assert_eq!(a.particles, Some(effect), "the effect stays");
    assert_eq!(a.camera, Some(Default::default()));
    assert_eq!((b.light, &c), (None, &Entity::new("c")), "none is made");

    // The one shown has the default, and another has not.
    let mut d = doc(&[
        r#"(name: "a", light: Some(()), props: Some((kind: "patrol", fields: [
            (key: "speed", value: F32(1.5))])))"#,
        r#"(name: "b", light: Some((radius: 2.0, intensity: 3.0)), props: Some((kind: "patrol",
            fields: [(key: "speed", value: F32(5.0))])))"#,
    ]);
    let speed = blocks::fields_at(block).field("speed");
    let radius = At::of("light.radius");
    let done = asked(&mut d, |_| {}, |e| e.reset = vec![radius, speed]);
    assert!(done.edited);
    let b = &d.scene.entities[1];
    let new = LightComponent::default();
    let light = b.light.clone().unwrap();
    assert_eq!((light.radius, light.intensity), (new.radius, 3.0));
    assert_eq!(
        b.block("patrol", 0).unwrap().get("speed"),
        Some(&PropValue::F32(1.5))
    );
    // Its marks offer it.
    let mut known = BTreeSet::new();
    blocks::resets(&d.scene.entities[0], &schema(), &mut |at| {
        _ = known.insert(at)
    });
    assert!(known.contains(&speed) && known.contains(&block));
}

/// A flag of a platform is that flag in the others: what they have there
/// besides stays. "Back to the PC look" is another thing, asked by name and
/// done to each.
#[test]
fn a_platform_goes_back_when_it_is_asked() {
    let start = [
        r#"(name: "a", platforms: (n64: Some((disabled: true))))"#,
        r#"(name: "b", platforms: (n64: Some((disabled: true, model: Some("models/robot"),
            scale: Some((0.5, 0.5, 0.5))))))"#,
        r#"(name: "c")"#,
        r#"(name: "d", platforms: (n64: Some((disabled: true, visible: Some(false)))))"#,
        r#"(name: "e", visible: false, platforms: (n64: Some((disabled: true))))"#,
    ];
    let n64 = |d: &Doc, i: usize| d.scene.entities[i].platforms.own(Target::N64).cloned();
    let mut d = doc(&start);
    // (As the panel leaves it: an entry with nothing in it goes.)
    frame(&mut d, &[], false, |e| {
        e.platforms.get_mut(Target::N64).as_mut().unwrap().disabled = false;
        e.platforms.prune();
    });
    assert_eq!([0, 2, 4].map(|i| n64(&d, i)), [None, None, None]);
    assert_eq!(n64(&d, 3).unwrap().visible, Some(false));
    let b = n64(&d, 1).expect("its own look");
    assert_eq!(b.model.as_deref(), Some("models/robot"));
    assert_eq!((b.scale, b.disabled), (Some([0.5; 3]), false));

    let mut d = doc(&start);
    let done = asked(
        &mut d,
        |_| {},
        |e| {
            e.each = vec![Box::new(|e| {
                crate::panels::platforms::follow(e, Target::N64)
            })];
        },
    );
    assert!(done.edited);
    for e in &d.scene.entities {
        assert_eq!(e.platforms, Default::default(), "{}", e.name);
    }
}

/// An instance made before its part had several blocks has the first one's
/// fields in `props`. Edited, its field goes to the field of the others,
/// wherever each has it, and what else each says there stays.
#[test]
fn an_override_is_compared_whatever_form_it_is_in() {
    let root = entity(
        r#"(name: "x", children: [(name: "bulb", blocks: [
            (kind: "patrol", fields: [(key: "speed", value: F32(1.0)), (key: "hp", value: I32(1))]),
            (kind: "door", fields: [])]),
            (name: "leg", props: Some((kind: "patrol", fields: [(key: "hp", value: I32(1))])))])"#,
    );
    let forms = Form::of("prefabs/x", &root);
    let names: Vec<_> = forms
        .iter()
        .map(|f| (f.target.as_str(), f.several))
        .collect();
    assert_eq!(names, [("bulb", true), ("leg", false)]);
    let inst = |overrides: &str| {
        format!(r#"(name: "i", prefab: Some((path: "prefabs/x", overrides: [{overrides}])))"#)
    };
    let old = |speed: &str| {
        inst(&format!(
            r#"(target: "bulb", props: [(key: "speed", value: F32({speed}))]),
               (target: "leg", visible: Some(false))"#
        ))
    };
    let new = inst(
        r#"(target: "bulb", blocks: [(kind: "patrol", fields: [(key: "speed", value: F32(4.0))])])"#,
    );
    let leg = inst(r#"(target: "leg", props: [(key: "hp", value: I32(5))])"#);
    let mut d = doc(&[&old("1.5"), &old("2.5"), &new, &leg]);
    let of = |d: &Doc, i: usize, target: &str, key: &str| {
        let inst = d.scene.entities[i].prefab.clone().unwrap();
        let o = fields::override_of(&inst, target);
        let block = o.blocks.iter().find(|b| b.kind == "patrol" && b.nth == 0);
        let own = block.and_then(|b| b.fields.iter().find(|f| f.key == key));
        let value = own.or(o.props.iter().find(|f| f.key == key));
        value.map(|f| f.value.clone())
    };
    let was = d.scene.clone();
    // Ticked in the first: as the panel does it, `props` go to the block's own
    // list then.
    let moved = |hp: i32| {
        entity(&inst(&format!(
            r#"(target: "bulb", blocks: [(kind: "patrol", fields: [
                (key: "speed", value: F32(1.5)), (key: "hp", value: I32({hp}))])]),
               (target: "leg", visible: Some(false))"#
        )))
    };
    asked(&mut d, |e| *e = moved(7), |e| e.forms = forms.clone());
    let speeds = [1.5, 2.5, 4.0].map(|v| Some(PropValue::F32(v)));
    assert_eq!(
        [0, 1, 2].map(|i| of(&d, i, "bulb", "speed")),
        speeds,
        "each its own"
    );
    for i in 0..4 {
        assert_eq!(of(&d, i, "bulb", "hp"), Some(PropValue::I32(7)), "{i}");
    }
    assert_eq!(of(&d, 3, "leg", "hp"), Some(PropValue::I32(5)));
    // An edit that is not for a part leaves it in the form it is in.
    *d.scene = was.clone();
    asked(
        &mut d,
        |e| e.prefab.as_mut().unwrap().overrides[1].tint = Some([9; 4]),
        |e| e.forms = forms.clone(),
    );
    for i in 0..4 {
        let part = |s: &Scene| fields::override_of(s.entities[i].prefab.as_ref().unwrap(), "bulb");
        assert_eq!(part(&d.scene), part(&was), "{i}");
        let leg = fields::override_of(d.scene.entities[i].prefab.as_ref().unwrap(), "leg");
        assert_eq!(leg.tint, Some([9; 4]));
    }
    // One taken off goes from who has it in the other form too.
    let hp = |hp: u8| {
        inst(&format!(
            r#"(target: "bulb", props: [(key: "speed", value: F32(1.5)), (key: "hp", value: I32({hp}))])"#
        ))
    };
    let mut d = doc(&[&hp(7), &hp(8)]);
    let without = entity(&inst(
        r#"(target: "bulb", blocks: [(kind: "patrol", fields: [(key: "speed", value: F32(1.5))])])"#,
    ));
    asked(&mut d, |e| *e = without, |e| e.forms = forms.clone());
    assert_eq!([0, 1].map(|i| of(&d, i, "bulb", "hp")), [None, None]);
}

/// Ticked in one, an override of a part goes to the instances without it, and
/// who has one of its own keeps it; the kind of its collider is a choice of
/// one of three, everybody's.
#[test]
fn an_override_ticked_leaves_the_ones_there_are() {
    let inst = |of: &str| {
        format!(
            r#"(name: "i", prefab: Some((path: "prefabs/x", overrides: [(target: "lid", {of})])))"#
        )
    };
    let mut d = doc(&[
        &inst("visible: Some(false)"),
        &inst(
            r#"transform: (pos: (1.0, 1.0, 1.0), rot: (0.0, 45.0, 0.0)), collider: Some(Remove),
               blocks: [(kind: "k", enabled: false)]"#,
        ),
        &inst("tint: Some((1, 2, 3, 4))"),
    ]);
    let lid = |d: &Doc, i: usize| {
        fields::override_of(d.scene.entities[i].prefab.as_ref().unwrap(), "lid")
    };
    frame(&mut d, &[], false, |e| {
        let o = &mut e.prefab.as_mut().unwrap().overrides[0];
        o.transform.rot = Some([0.0, 90.0, 0.0]);
        o.transform.pos = Some([7.0; 3]);
        o.blocks.push(BlockOverride {
            kind: "k".into(),
            enabled: Some(true),
            ..Default::default()
        });
        o.collider = Some(trino_scene::ColliderOverride::Replace(Default::default()));
    });
    let (b, c) = (lid(&d, 1), lid(&d, 2));
    assert_eq!(b.transform.rot, Some([0.0, 45.0, 0.0]), "its own");
    assert_eq!(b.transform.pos, Some([1.0; 3]));
    assert_eq!(b.blocks[0].enabled, Some(false));
    assert_eq!(c.transform.rot, Some([0.0, 90.0, 0.0]));
    assert_eq!(c.transform.pos, Some([7.0; 3]));
    assert_eq!(c.blocks[0].enabled, Some(true));
    let own = Some(trino_scene::ColliderOverride::Replace(Default::default()));
    assert_eq!(
        (b.collider, c.collider),
        (own.clone(), own),
        "chosen for all"
    );
    // An axis of it, typed.
    frame(&mut d, &[], false, |e| {
        let t = &mut e.prefab.as_mut().unwrap().overrides[0].transform;
        t.rot = Some([5.0, 90.0, 0.0]);
        t.pos = Some([7.0, 8.0, 7.0]);
    });
    let b = lid(&d, 1).transform;
    assert_eq!(b.rot, Some([5.0, 45.0, 0.0]));
    assert_eq!(b.pos, Some([1.0, 8.0, 1.0]));
}

/// A place typed and then dragged, with no click between: two edits, and the
/// drag starts from what was typed. A drag through the start, or through
/// nothing, ends where it says; so does one of a part of an instance.
#[test]
fn a_drag_starts_where_the_last_edit_ended() {
    let at = |x: f32, s: f32| {
        format!(
            r#"(name: "e", transform: (pos: ({x:?}, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: ({s:?}, 1.0, 1.0)))"#
        )
    };
    let mut d = doc(&[&at(0.0, 1.0), &at(10.0, 4.0)]);
    let x = |d: &Doc| [0, 1].map(|i| d.scene.entities[i].transform.pos[0]);
    let s = |d: &Doc| [0, 1].map(|i| d.scene.entities[i].transform.scale[0]);
    frame(&mut d, &["transform.pos.0"], false, |e| {
        e.transform.pos[0] = 5.0
    });
    d.commit(false);
    for i in 1..=17 {
        frame(&mut d, &[], true, |e| {
            e.transform.pos[0] = 5.0 + i as f32 / 10.0
        });
        d.commit(false);
    }
    assert_eq!(x(&d), [6.7, 6.7]);
    d.commit(true);
    assert!(d.undo());
    assert_eq!(x(&d), [5.0, 5.0], "what was typed is a step of its own");
    assert!(d.undo());
    assert_eq!(x(&d), [0.0, 10.0]);
    d.select_many(vec![vec![0], vec![1]]);
    // Through nothing and back, frame by frame.
    for now in [0.7, 0.3, 0.0, 0.0, 0.1, 0.35, 2.0] {
        frame(&mut d, &[], true, |e| e.transform.scale[0] = now);
        d.commit(false);
    }
    assert_eq!(s(&d), [2.0, 8.0], "twice as large, each");
    frame(&mut d, &[], true, |e| e.transform.scale[0] = 0.0);
    assert_eq!(s(&d), [0.0, 0.0]);
    d.commit(true);
    assert!(d.undo());
    assert_eq!(s(&d), [1.0, 4.0], "one step");

    let lid = |of: &str| {
        format!(
            r#"(name: "i", prefab: Some((path: "prefabs/x", overrides: [(target: "lid",
                transform: ({of}))])))"#
        )
    };
    let mut d = doc(&[
        &lid("pos: (0.0, 10.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)"),
        &lid("pos: (45.0, 20.0, 0.0), rot: (0.0, 45.0, 0.0), scale: (2.0, 2.0, 2.0)"),
        &lid("scale: (3.0, 3.0, 3.0)"),
    ]);
    for i in 1..=5 {
        frame(&mut d, &[], true, |e| {
            let t = &mut e.prefab.as_mut().unwrap().overrides[0].transform;
            t.pos.as_mut().unwrap()[0] = i as f32;
            t.rot.as_mut().unwrap()[1] = 3.0 * i as f32;
            t.scale.as_mut().unwrap()[2] = 1.0 + i as f32 / 5.0;
        });
        d.commit(false);
    }
    let of = |i: usize| d.scene.entities[i].prefab.as_ref().unwrap().overrides[0].transform;
    let b = of(1);
    assert_eq!(b.pos, Some([50.0, 20.0, 0.0]));
    assert_eq!(b.rot, Some([0.0, 60.0, 0.0]));
    assert_eq!(b.scale, Some([2.0, 2.0, 4.0]));
    let c = of(2);
    assert_eq!((c.pos, c.rot, c.scale), (None, None, Some([3.0, 3.0, 6.0])));
}

/// A number that is none, in a file somebody broke, is no edit: it does not
/// go to the others, frame after frame.
#[test]
fn a_value_that_is_no_number_is_no_edit() {
    let of = |x: &str| {
        format!(
            r#"(name: "e", transform: (pos: ({x}, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), props: Some((kind: "k", fields: [
                (key: "l", value: F32s([{x}, 1.0]))])),
                model: Some((path: "models/a", lod: [(distance: 5.0,
                    platforms: (n64: Some(At({x}))))])),
                prefab: Some((path: "prefabs/a", overrides: [(target: "lid", added: [(name: "own",
                    transform: (pos: ({x}, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)))])])))"#
        )
    };
    let mut d = doc(&[&of("NaN"), &of("2.0")]);
    let had = d.scene.entities[1].clone();
    assert!(!frame(&mut d, &[], false, |_| {}).edited);
    assert!(frame(&mut d, &[], false, |e| e.visible = false).edited);
    let mut want = had;
    want.visible = false;
    assert_eq!(d.scene.entities[1], want);
}

/// "Give it to all" is for the ones without; what is not for an entity stays
/// out of it, and how many is said.
#[test]
fn what_is_given_to_all_says_who_was_left_out() {
    let model =
        |m: &str, more: &str| format!(r#"(name: "e", model: Some((path: "models/{m}")), {more})"#);
    let mut d = doc(&[
        &model(
            "a",
            r#"outline: Some((radius: 2.0)), anim_graph: Some((graph: "anim/a")),
            props: Some((kind: "k", fields: [(key: "n", value: I32(1))]))"#,
        ),
        &model(
            "a",
            r#"props: Some((kind: "k", fields: [(key: "n", value: I32(2))]))"#,
        ),
        &model("b", r#"anim_graph: Some((graph: "anim/b", state: "s"))"#),
        r#"(name: "e")"#,
    ]);
    let e = |d: &Doc, i: usize| d.scene.entities[i].clone();
    let done = frame(&mut d, &["outline.has"], false, |_| {});
    let says = "1 of the 4 selected stayed as they were";
    assert!(done.says.is_some_and(|s| s.starts_with(says)));
    let has = [0, 1, 2, 3].map(|i| e(&d, i).outline.is_some());
    assert_eq!(has, [true, true, true, false]);
    let done = frame(
        &mut d,
        &["anim_graph.has", "anim_graph.graph"],
        false,
        |_| {},
    );
    assert!(done.says.is_some_and(|s| s.starts_with("2 of the 4")));
    let graph = |i: usize| e(&d, i).anim_graph.map(|g| g.graph);
    assert_eq!(
        [1, 2, 3].map(graph),
        [Some("anim/a".into()), Some("anim/b".into()), None]
    );
    // Another graph chosen is for the same mesh too; its root motion is any
    // graph's.
    frame(&mut d, &[], false, |e| {
        let g = e.anim_graph.as_mut().unwrap();
        (g.graph, g.root_motion) = ("anim/a2".into(), !g.root_motion);
    });
    let g = [0, 1, 2].map(|i| e(&d, i).anim_graph.unwrap());
    assert_eq!(g[1], g[0]);
    assert_eq!(
        (g[2].graph.as_str(), g[2].state.as_deref()),
        ("anim/b", Some("s"))
    );
    assert_eq!(g[2].root_motion, g[0].root_motion);
    // A block: who has one keeps its values.
    let at = blocks::block_at("k", 0).has();
    let done = asked(&mut d, |_| {}, |e| e.said = vec![at]);
    assert_eq!(done.says, None);
    let n = [1, 2, 3].map(|i| e(&d, i).block("k", 0).and_then(|b| b.get("n").cloned()));
    assert_eq!(n, [2, 1, 1].map(|n| Some(PropValue::I32(n))));
}

/// What is done to a block says how many of the others had none.
#[test]
fn a_block_edit_says_who_it_was_not_done_to() {
    let k = r#"(name: "e", props: Some((kind: "k", fields: [])))"#;
    let mut d = doc(&[k, k, r#"(name: "e")"#]);
    let which = Which::new("k", 0);
    let done = asked(&mut d, |_| {}, |e| e.block = Some(BlockEdit::Remove(which)));
    let says = "1 of the 3 selected stayed as they were: they have no `k`";
    assert_eq!((done.edited, done.says.as_deref()), (true, Some(says)));
    assert!(d.scene.entities.iter().all(|e| e.blocks().count() == 0));
}

/// What was changed in the parts of a prefab goes with it.
#[test]
fn another_prefab_leaves_no_override_of_the_old_one() {
    let of = |p: &str, t: &str| {
        format!(
            r#"(name: "i", prefab: Some((path: "prefabs/{p}", overrides: [(target: "{t}", visible: Some(false))])))"#
        )
    };
    let mut d = doc(&[&of("x", "lid"), &of("x", "leg"), &of("z", "arm")]);
    let new = trino_scene::PrefabInstance::new("prefabs/y");
    let to = new.clone();
    frame(&mut d, &[], false, |e| e.prefab = Some(to));
    for (i, e) in d.scene.entities.iter().enumerate() {
        assert_eq!(e.prefab.as_ref(), Some(&new), "{i}");
    }
}

/// The marks are worked out again after an edit, one of this frame too, and
/// for another selection; only then.
#[test]
fn what_is_kept_of_a_selection_follows_the_scene() {
    let mut d = doc(&[
        r#"(name: "a")"#,
        r#"(name: "b", visible: false)"#,
        r#"(name: "c")"#,
    ]);
    let mut watch = Watch::default();
    let mut look = |d: &mut Doc| {
        let shown = d.scene.entities[0].clone();
        watch.mixed(d, &shown)
    };
    let visible = |m: &Mixed| m.count(At::of("visible"));
    let first = look(&mut d);
    assert_eq!((first.others, visible(&first)), (2, 1));
    assert!(Rc::ptr_eq(&first, &look(&mut d)));
    // The undo step of an edit in progress is not there yet.
    let done = frame(&mut d, &["visible"], false, |_| {});
    assert!(done.edited);
    assert_eq!(visible(&look(&mut d)), 0);
    d.commit(true);
    d.scene.entities[1].visible = false;
    assert_eq!(visible(&look(&mut d)), 1);
    d.select_many(vec![vec![0], vec![2]]);
    assert_eq!(look(&mut d).others, 1);
}

/// A block takes a field it lacks with the values pasted on it.
#[test]
fn a_field_a_block_lacks_is_pasted() {
    let mut from = Entity::new("a");
    let speed = |v| PropsComponent::new("patrol").with("speed", PropValue::F32(v));
    from.set_blocks(vec![speed(2.0).with("mode", PropValue::Enum("run".into()))]);
    let part = Part::Block(Which::new("patrol", 0));
    let text = copy(&from, &part).unwrap();
    let mut scene = Scene::new("t");
    scene.entities = vec![Entity::new("b")];
    scene.entities[0].set_blocks(vec![speed(5.0)]);
    let mut scene = Tracked::new(scene);
    paste(&mut scene, &[vec![0]], &part, &text, Some(&schema())).unwrap();
    assert_eq!(scene.entities[0].blocks().next(), from.blocks().next());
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
        ["z", "new"],
        "`y` went, `new` came"
    );
}

/// What is done to an element of a list, or to its place, is done to the same
/// place of the others' lists; what they have in the rest of it stays.
#[test]
fn a_list_is_edited_by_element() {
    let of = |v: &str| {
        format!(r#"(name: "e", props: Some((kind: "k", fields: [(key: "l", value: I32s({v}))])))"#)
    };
    let l = |d: &Doc, i: usize| match d.scene.entities[i].props.as_ref().unwrap().get("l") {
        Some(PropValue::I32s(l)) => l.clone(),
        other => panic!("{other:?}"),
    };
    let start = [of("[1, 2, 3]"), of("[7, 8]"), of("[9]"), of("[1, 2, 3]")];
    let start: Vec<&str> = start.iter().map(String::as_str).collect();
    let set = |e: &mut Entity, v: Vec<i32>| {
        e.props.as_mut().unwrap().fields[0].value = PropValue::I32s(v);
    };
    for (now, b, c) in [
        (vec![1, 5, 3], vec![7, 5], vec![9]),
        // The last one, which no other has.
        (vec![1, 2, 5], vec![7, 8], vec![9]),
        // Another at the end, at the start and between two.
        (vec![1, 2, 3, 4], vec![7, 8, 4], vec![9, 4]),
        (vec![0, 1, 2, 3], vec![0, 7, 8], vec![0, 9]),
        (vec![1, 1, 2, 3], vec![7, 1, 8], vec![9, 1]),
        // The first, the second and the third gone.
        (vec![2, 3], vec![8], vec![]),
        (vec![1, 3], vec![7], vec![9]),
        (vec![1, 2], vec![7, 8], vec![9]),
        (vec![], vec![], vec![]),
        // To another place: the first to the end, the last to the start.
        (vec![2, 3, 1], vec![8, 7], vec![9]),
        (vec![3, 1, 2], vec![7, 8], vec![9]),
        (vec![2, 1, 3], vec![8, 7], vec![9]),
        // Several at once.
        (vec![4, 5, 6], vec![4, 5], vec![4]),
    ] {
        let mut d = doc(&start);
        frame(&mut d, &[], false, |e| set(e, now.clone()));
        let has = [0, 1, 2, 3].map(|i| l(&d, i));
        assert_eq!(has, [now.clone(), b, c, now.clone()], "{now:?}");
        // Said of the list, all of it is given.
        let at = blocks::fields_at(blocks::block_at("k", 0)).field("l");
        asked(&mut d, |_| {}, |e| e.said = vec![at]);
        assert_eq!([1, 2, 3].map(|i| l(&d, i)), [&now; 3].map(Vec::clone));
    }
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

/// An edit of a part that also changes what the instance adds there: another
/// instance's own entities stay, and those they had alike follow.
#[test]
fn what_an_instance_adds_is_not_lost_to_anothers() {
    let of = |n: &str, light: &str, own: &str| {
        format!(
            r#"(name: "{n}", prefab: Some((path: "prefabs/x", overrides: [
                (target: "door", light: {light}, added: [(name: "{own}")])])))"#
        )
    };
    let added = |d: &Doc, i: usize| {
        let o = fields::override_of(d.scene.entities[i].prefab.as_ref().unwrap(), "door");
        let names: Vec<_> = o.added.iter().map(|e| e.name.clone()).collect();
        (names, o.light.is_some())
    };
    let all = ["a", "b", "c"].map(|n| of(n, "Some(Remove)", if n == "b" { "b" } else { "a" }));
    let mut d = doc(&all.each_ref().map(|s| &s[..]));
    // (Remove the override of the part.)
    frame(&mut d, &[], false, |e| {
        e.prefab.as_mut().unwrap().overrides.clear();
    });
    assert_eq!(added(&d, 0), (vec![], false));
    assert_eq!(added(&d, 1), (vec!["b".into()], false));
    assert_eq!(added(&d, 2), (vec![], false));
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
        let mut s2 = Tracked::new(scene.clone());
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
        "particles",
        "camera",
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
    // (Of the mesh and of the graph of the first.)
    kinds.push(entity(
        r#"(name: "m", model: Some((path: "models/a", anim: Some((clip: "walk", speed: 1.5)),
            materials: ["", "materials/b"])),
            anim_graph: Some((graph: "anim/a", state: "t", params: {"p": 2.0})))"#,
    ));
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
        (
            "Sphere(radius: 1.0)",
            r#"Cell(size: (1.0, 2.0, 3.0), exterior: true, environment: Some((ambient: 0.5)))"#,
        ),
        (
            "Sphere(radius: 1.0)",
            r#"Portal(size: (1.0, 2.0, 3.0), a: "x", b: "y", open: false, preload: 1.0,
                limit: 1.0, stand_in: true)"#,
        ),
    ] {
        kinds.push(entity(&format!(
            r#"(name: "k", collider: Some((shape: {shape})), vis: Some({vis}))"#
        )));
    }
    for area in [
        r#"Mesh("models/a")"#,
        r#"Mesh("models/b")"#,
        r#"Map(file: "a.png", size: (3.0, 4.0))"#,
        r#"Map(file: "b.png", size: (5.0, 6.0))"#,
    ] {
        kinds.push(entity(&format!(
            r#"(name: "k", foliage: Some((rules: "foliage/a", area: {area})))"#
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
    let rows = rows_of_the_inspector();
    for path in &rows {
        let at = At::of(path);
        assert!(
            known.contains(&at) || known.contains(&at.has()),
            "no field is called `{path}`"
        );
    }
    assert!(rows.len() > 50, "{} rows", rows.len());
}

/// What `at` is called, for a failure to say.
fn called(at: At) -> String {
    let rows = rows_of_the_inspector().into_iter();
    let mut names: Vec<_> = rows.map(|n| (At::of(&n), n)).collect();
    for kind in ["k", "patrol"] {
        names.push((blocks::block_at(kind, 0), kind.to_string()));
    }
    for _ in 0..4 {
        if let Some((_, name)) = names.iter().find(|(a, _)| *a == at) {
            return name.clone();
        }
        let inside = |(a, n): &(At, String)| {
            let fields = [
                "has", "is", "fields", "n", "l", "n64", "scale", "x", "y", "g",
            ];
            let mut all = fields.map(|f| (a.field(f), format!("{n}.{f}"))).to_vec();
            all.extend((0..5).map(|i| (a.index(i), format!("{n}[{i}]"))));
            all
        };
        names = names.iter().flat_map(inside).collect();
    }
    format!("{at:?}")
}

/// The path of every row the panels draw of a component.
fn rows_of_the_inspector() -> Vec<String> {
    let source = include_str!("../panels/inspector.rs");
    let rows = source.split(".row(\"").skip(1);
    let paths = rows.map(|part| part.split('"').next().unwrap().to_string());
    paths.filter(|p| !p.is_empty()).collect()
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
