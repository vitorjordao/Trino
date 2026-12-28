//! The dots of the Shape tool over whole scenes, without a window: which
//! there are, that they go with the mouse, what they write and when a drag
//! on one ends. The forms' own sums are in [`super::super::volume`].

use trino_scene::schema::PropsSchema;
use trino_scene::{
    BlockOverride, Entity, Override, Prefab, PrefabInstance, PropsComponent, RampDirDef, Transform,
};

use super::super::snap::Steps;
use super::super::tests::{World, drawn, view};
use super::*;

const SCHEMA: &str = r#"(version: 1, kinds: [
    (kind: "guard", fields: [
        (key: "sight", default: F32(4.0), min: 0.5, max: 6.0,
         gizmo: Sphere(offset: "eyes", label: "Sees")),
        (key: "eyes", default: Vec3((0.0, 1.0, 0.0)), max: 3.0),
        (key: "post", default: Vec3((0.0, 0.0, 0.0)), gizmo: Point),
        (key: "area", default: Vec3((2.0, 2.0, 2.0)), min: 0.0, gizmo: Box(scaled: true)),
        (key: "walk", default: Vec3s([]), gizmo: Path),
        (key: "speed", default: F32(1.0)),
    ]),
    (kind: "zone", fields: [
        (key: "size", default: Vec3((1.0, 1.0, 1.0)), gizmo: Box(offset: "center")),
        (key: "center", default: Vec3((0.0, 0.0, 0.0))),
    ]),
])"#;

fn guard(fields: &[(&str, PropValue)]) -> Option<PropsComponent> {
    Some(PropsComponent {
        kind: "guard".into(),
        enabled: true,
        fields: fields
            .iter()
            .map(|(k, v)| PropField::new(*k, v.clone()))
            .collect(),
    })
}

fn collides(shape: ShapeDef, offset: [f32; 3]) -> Option<ColliderComponent> {
    Some(ColliderComponent {
        shape,
        offset,
        ..Default::default()
    })
}

fn world(entities: Vec<Entity>) -> World {
    let mut w = World::new(entities);
    let schema = PropsSchema::from_ron(SCHEMA).unwrap();
    assert!(schema.problems().is_empty(), "{:?}", schema.problems());
    w.lib.props_schema = Some(schema);
    w.resolve();
    w
}

fn input<'a>(w: &'a World, sel: Option<&'a [usize]>) -> ViewInput<'a> {
    ViewInput {
        selected: sel,
        ..w.input(&[], &[])
    }
}

const ABOUT: Vec3 = Vec3::new(0.0, 1.0, 0.0);

fn things_of(w: &World, sel: Option<&[usize]>, proj: &Proj) -> Vec<Thing> {
    things(&input(w, sel), proj, ABOUT)
}

fn steps(length: f32) -> Held {
    let steps = Steps {
        length,
        ..Steps::default()
    };
    Held {
        snap: Snap { on: true, steps },
        ..Held::default()
    }
}

/// One frame of the view, its edit put in the scene.
fn frame(
    w: &mut World,
    tools: &mut Tools,
    sel: Option<&[usize]>,
    proj: &Proj,
    mouse: Mouse,
    held: &Held,
) -> Option<Edit> {
    let (_, edit) = tools.shape(proj, &input(w, sel), ABOUT, &mouse, held);
    if let Some(edit) = &edit {
        edit.clone().apply(&mut w.scene);
        w.resolve();
    }
    edit
}

fn holding(from: Pos2, at: Pos2, starts: bool) -> Mouse {
    Mouse {
        press: Some(from),
        over: Some(at),
        at: Some(at),
        starts,
        down: true,
    }
}

/// The button goes down at `path[0]` and up at the last of them.
fn drag(
    w: &mut World,
    tools: &mut Tools,
    sel: Option<&[usize]>,
    proj: &Proj,
    held: &Held,
    path: &[Pos2],
) -> Option<Edit> {
    let mut last = None;
    for (i, at) in path[1..].iter().enumerate() {
        let edit = frame(w, tools, sel, proj, holding(path[0], *at, i == 0), held);
        last = edit.or(last);
        assert_eq!(tools.dragging(), last.is_some(), "step {i}");
    }
    let up = Mouse {
        over: path.last().copied(),
        at: path.last().copied(),
        ..Mouse::default()
    };
    let edit = frame(w, tools, sel, proj, up, held);
    assert!(!tools.dragging());
    edit.or(last)
}

fn near(a: Vec3, b: Vec3, by: f32) -> bool {
    let d = a - b;
    d.dot(d).sqrt() < by
}

fn views() -> [Proj; 3] {
    let at = Vec3::new(0.5, 1.0, 0.0);
    [
        view(Vec3::new(3.0, 5.0, -14.0), at),
        view(Vec3::new(-11.0, 2.0, -6.0), at),
        view(Vec3::new(6.0, 11.0, 7.0), at),
    ]
}

/// Entities with every kind of dot, each under a parent that turns, scales
/// and mirrors.
fn one_of_each() -> World {
    let mut all = Vec::new();
    for (name, shape) in [
        (
            "box",
            ShapeDef::Box {
                size: [2.0, 1.0, 1.5],
            },
        ),
        ("ball", ShapeDef::Sphere { radius: 0.8 }),
        (
            "capsule",
            ShapeDef::Capsule {
                radius: 0.4,
                height: 2.0,
            },
        ),
        (
            "ramp",
            ShapeDef::Ramp {
                size: [1.0, 1.0, 2.0],
                dir: RampDirDef::NegZ,
            },
        ),
    ] {
        let mut e = Entity::new(name);
        e.collider = collides(shape, [0.2, 0.5, -0.1]);
        all.push(e);
    }
    let mut auto = drawn("auto", "box", [0.0; 3]);
    auto.collider = collides(ShapeDef::Auto, [0.0, 0.25, 0.0]);
    all.push(auto);
    for (name, kind) in [
        ("point", LightKindDef::Point),
        (
            "spot",
            LightKindDef::Spot {
                inner: 15.0,
                outer: 35.0,
            },
        ),
    ] {
        let mut e = Entity::new(name);
        e.light = Some(LightComponent {
            kind,
            radius: 3.0,
            ..Default::default()
        });
        all.push(e);
    }
    let mut e = Entity::new("guard");
    e.props = guard(&[
        ("sight", PropValue::F32(2.0)),
        ("eyes", PropValue::Vec3([0.0, 1.5, 0.0])),
        ("post", PropValue::Vec3([1.0, 0.0, 1.0])),
        ("area", PropValue::Vec3([2.0, 1.0, 3.0])),
        ("walk", PropValue::Vec3s(vec![[0.0; 3], [1.0; 3]])),
        ("speed", PropValue::F32(3.0)),
    ]);
    all.push(e);
    let mut parent = Entity::new("parent").at([0.5, 0.5, 0.0]);
    parent.transform = Transform {
        rot: [10.0, 35.0, 5.0],
        scale: [-1.5, 1.0, 0.8],
        ..parent.transform
    };
    parent.children = all;
    world(vec![parent])
}

/// Every dot of every kind, from three sides: taken to where its number
/// would be another, it is there, under the mouse, and the file says so.
/// Back where it began, the file has its bits.
#[test]
fn every_dot_goes_with_the_mouse() {
    let mut seen = 0;
    for proj in views() {
        let first = one_of_each();
        let mut all: Vec<Option<Vec<usize>>> = (0..8).map(|i| Some(vec![0, i])).collect();
        all.push(None);
        for sel in all {
            let sel = sel.as_deref();
            let before = things_of(&first, sel, &proj);
            assert!(!before.is_empty(), "{sel:?}");
            for (i, t) in before.iter().enumerate() {
                for (dot, at) in t.dots() {
                    let to = match (dot, &t.kind) {
                        (Dot::Of(Part::Center), _) => {
                            let (u, v) = across(proj.forward());
                            at + u * 0.4 - v * 0.3
                        }
                        (Dot::Of(_), Kind::Collider { volume, .. } | Kind::Prop { volume, .. }) => {
                            at + turn::unit(at - volume.at(Part::Center)) * 0.4
                        }
                        (Dot::Reach(dir), _) => at + dir * 0.7,
                        (Dot::Cone { outer, side }, Kind::Light { lit, .. }) => {
                            let LightKind::Spot { dir, .. } = lit.kind else {
                                panic!("a cone of a point light");
                            };
                            let a = if outer { 42.0f32 } else { 9.0 }.to_radians();
                            lit.pos + (dir * a.cos() + side * a.sin()) * lit.radius
                        }
                        (Dot::Sun, Kind::Sun { about, far, .. }) => {
                            let [x, y, z] = sun_dir(-20.0, 50.0);
                            // (On the side the dot is on.)
                            let d = Vec3::new(x, y, z);
                            let front = (at - *about).dot(proj.forward()) <= 0.0;
                            if (d.dot(proj.forward()) >= 0.0) != front {
                                continue;
                            }
                            *about - d * *far
                        }
                        other => panic!("{other:?}"),
                    };
                    let (Some(p), Some(q)) = (proj.project(at), proj.project(to)) else {
                        panic!("{dot:?} is in view");
                    };
                    // (A line seen end on goes nowhere, and says so.)
                    if (q - p).length() < 9.0 {
                        continue;
                    }
                    let mut w = one_of_each();
                    let mut tools = Tools::default();
                    // (Two dots at one place: the nearest is the first.)
                    let held = Held::default();
                    let mouse = holding(p, p + (q - p) * 0.5, true);
                    let (shown, edit) = tools.shape(&proj, &input(&w, sel), ABOUT, &mouse, &held);
                    if shown.hot != Some((i, dot)) {
                        continue;
                    }
                    edit.unwrap().apply(&mut w.scene);
                    w.resolve();
                    let mouse = holding(p, q, false);
                    frame(&mut w, &mut tools, sel, &proj, mouse, &held).unwrap();
                    let now = things_of(&w, sel, &proj);
                    let found = now[i].dots().into_iter().find(|(d, _)| match (d, dot) {
                        // (A spot's own way does not change; a point of it may
                        // by a bit.)
                        (Dot::Cone { outer: a, side: s }, Dot::Cone { outer: b, side }) => {
                            *a == b && near(*s, side, 1e-3)
                        }
                        (Dot::Reach(a), Dot::Reach(b)) => near(*a, b, 1e-3),
                        (d, dot) => *d == dot,
                    });
                    let is = proj.project(found.unwrap().1).unwrap();
                    assert!((is - q).length() < 1.5, "{sel:?} {dot:?}: {is:?} {q:?}");
                    assert!(w.scene != first.scene, "{sel:?} {dot:?}");
                    seen += 1;
                    // Still the same drag; back at its start, as it was.
                    let mouse = holding(p, p, false);
                    let edit = frame(&mut w, &mut tools, sel, &proj, mouse, &held);
                    assert!(edit.is_some() && w.scene == first.scene, "{dot:?}");
                }
            }
        }
    }
    // (51 dots from three sides, less the ones end on or behind another.)
    assert!(seen > 100, "{seen}");
}

/// A dot for each number the file has, and for nothing else.
#[test]
fn what_has_dots() {
    let w = one_of_each();
    let proj = views()[0];
    let count = |i: usize| {
        let t = things_of(&w, Some(&[0, i]), &proj);
        t.iter().map(|t| t.dots().len()).collect::<Vec<_>>()
    };
    assert_eq!(count(0), [7], "a box: six faces and its center");
    assert_eq!(count(1), [7], "a ball");
    assert_eq!(count(2), [7], "a capsule: two caps, four sides, its center");
    assert_eq!(count(3), [7], "a ramp");
    assert_eq!(count(4), [1], "the model's box: only the offset");
    assert_eq!(count(5), [6], "a point light");
    assert_eq!(count(6), [9], "a spot: its reach and two cones");
    // The guard: a ball and its offset; the offset of none; a point; a box
    // with none. No path (its points are another tool's), no speed.
    assert_eq!(count(7), [7, 1, 6]);
    // A parent has none of its children's.
    assert!(things_of(&w, Some(&[0]), &proj).is_empty());
    // The sun where nothing is selected; a prefab has none.
    let sun = things_of(&w, None, &proj);
    assert!(matches!(
        sun[..],
        [Thing {
            kind: Kind::Sun { .. },
            ..
        }]
    ));
    let prefab = ViewInput {
        prefab: true,
        ..input(&w, None)
    };
    assert!(things(&prefab, &proj, ABOUT).is_empty());
    // Without the schema, a prop is only a number.
    let plain = ViewInput {
        props_schema: None,
        ..input(&w, Some(&[0, 7]))
    };
    assert!(things(&plain, &proj, ABOUT).is_empty());
}

/// Of an instance only what it says itself has dots: its prefab's numbers
/// are not the scene's to change.
#[test]
fn an_instance_has_the_dots_of_its_overrides() {
    let mut part = Entity::new("eye").at([0.0, 1.0, 0.0]);
    part.collider = collides(ShapeDef::Sphere { radius: 0.5 }, [0.0; 3]);
    part.props = guard(&[
        ("sight", PropValue::F32(2.0)),
        ("eyes", PropValue::Vec3([0.0, 1.0, 0.0])),
    ]);
    let mut root = Entity::new("tower");
    root.collider = collides(ShapeDef::Box { size: [1.0; 3] }, [0.0; 3]);
    root.children = vec![part];
    let mut e = Entity::new("here").at([1.0, 0.0, 0.0]);
    let over = |target: &str, collider, props: &[(&str, PropValue)]| {
        let mut o: Override = ron::from_str(&format!("(target: {target:?})")).unwrap();
        o.collider = collider;
        o.props = guard(props).unwrap().fields;
        o
    };
    e.prefab = Some(PrefabInstance::new("prefabs/tower"));
    let mut w = world(vec![e]);
    w.lib
        .prefabs
        .insert("prefabs/tower".into(), Prefab::new(root));
    w.resolve();
    assert_eq!(w.resolved.items.len(), 3, "{:?}", w.resolved.warnings);
    let proj = views()[0];
    let sel: Option<&[usize]> = Some(&[0]);
    assert!(things_of(&w, sel, &proj).is_empty());

    let ball = collides(ShapeDef::Sphere { radius: 0.75 }, [0.0; 3]).unwrap();
    w.scene.entities[0].prefab.as_mut().unwrap().overrides = vec![
        over("", Some(ColliderOverride::Remove), &[]),
        over(
            "eye",
            Some(ColliderOverride::Replace(ball)),
            &[("sight", PropValue::F32(3.0))],
        ),
    ];
    w.resolve();
    let all = things_of(&w, sel, &proj);
    let places: Vec<Place> = all.iter().map(|t| t.place).collect();
    assert_eq!(places, [Place::Part(1); 2]);
    // The sight is around the prefab's own eyes, which the instance does not
    // give and cannot move: no center.
    let Kind::Prop { volume, .. } = &all[1].kind else {
        panic!("{all:?}");
    };
    assert!(near(
        volume.at(Part::Center),
        Vec3::new(1.0, 2.0, 0.0),
        1e-4
    ));
    assert_eq!((all[0].dots().len(), all[1].dots().len()), (7, 6));

    let was = w.scene.entities[0].clone();
    for (i, held) in [steps(0.5), steps(0.5)].into_iter().enumerate() {
        let side = Dot::Of(Part::Radius(0, true));
        let at = things_of(&w, sel, &proj)[i]
            .dots()
            .into_iter()
            .find(|(d, _)| *d == side)
            .unwrap()
            .1;
        let [p, q] = [at, at + Vec3::new(0.4, 0.0, 0.0)].map(|v| proj.project(v).unwrap());
        drag(&mut w, &mut Tools::default(), sel, &proj, &held, &[p, q]).unwrap();
    }
    let mut want = was;
    let o = &mut want.prefab.as_mut().unwrap().overrides[1];
    o.collider =
        collides(ShapeDef::Sphere { radius: 1.0 }, [0.0; 3]).map(ColliderOverride::Replace);
    o.props[0].value = PropValue::F32(3.5);
    assert_eq!(w.scene.entities[0], want);
}

fn block(kind: &str, fields: &[(&str, PropValue)]) -> PropsComponent {
    PropsComponent {
        kind: kind.into(),
        ..guard(fields).unwrap()
    }
}

/// Of an entity with several blocks each has its dots, a second of one kind
/// too, around its own offset; a drag writes the block it is of.
#[test]
fn each_block_has_its_own_dots() {
    let zone = |x: f32| {
        block(
            "zone",
            &[
                ("size", PropValue::Vec3([1.0; 3])),
                ("center", PropValue::Vec3([x, 0.0, 0.0])),
            ],
        )
    };
    let plain = block("nobody", &[("size", PropValue::Vec3([1.0; 3]))]);
    let sel: Option<&[usize]> = Some(&[0]);
    let face = Dot::Of(Part::Face(0, true));
    // One in `props` and the rest in `blocks`, or all of them there.
    for apart in [true, false] {
        let mut e = Entity::new("e");
        let all = [zone(0.0), plain.clone(), zone(3.0)];
        if apart {
            e.props = Some(all[0].clone());
            e.blocks = all[1..].to_vec();
        } else {
            e.set_blocks(all.to_vec());
        }
        let mut w = world(vec![e.clone()]);
        let centers: Vec<f32> = things_of(&w, sel, &views()[0])
            .iter()
            .map(|t| match &t.kind {
                Kind::Prop { volume, .. } => volume.at(Part::Center).x,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(centers, [0.0, 3.0]);
        let x = Vec3::new(0.5, 0.0, 0.0);
        take(&mut w, sel, 1, face, x, &steps(0.5));
        let mut want = e;
        let second = want.blocks_mut().nth(2).unwrap();
        second.fields[0].value = PropValue::Vec3([1.5, 1.0, 1.0]);
        second.fields[1].value = PropValue::Vec3([3.25, 0.0, 0.0]);
        assert_eq!(w.scene.entities[0], want);
    }
}

/// An instance names a block by its kind and which of them it is: its dots
/// write that, and of two that say one thing the last, which has its way.
#[test]
fn an_instances_blocks_have_dots() {
    let zone = |size: f32| block("zone", &[("size", PropValue::Vec3([size; 3]))]);
    let mut root = Entity::new("tower");
    root.set_blocks(vec![zone(1.0), zone(2.0)]);
    let mut e = Entity::new("here");
    let mut instance = PrefabInstance::new("prefabs/tower");
    let by = |nth: usize, size: f32| BlockOverride {
        kind: "zone".into(),
        nth,
        fields: zone(size).fields,
        ..Default::default()
    };
    instance.overrides = vec![Override {
        props: zone(3.0).fields,
        blocks: vec![by(1, 4.0), by(0, 7.0), by(7, 6.0)],
        ..Default::default()
    }];
    e.prefab = Some(instance);
    let mut w = world(vec![e]);
    let prefab = Prefab::new(root);
    w.lib.prefabs.insert("prefabs/tower".into(), prefab);
    w.resolve();
    let sel: Option<&[usize]> = Some(&[0]);
    let sizes = |w: &World| -> Vec<f32> {
        let all = things_of(w, sel, &views()[0]);
        let size = |t: &Thing| match &t.kind {
            Kind::Prop {
                volume:
                    Volume {
                        form: Form::Box(size),
                        ..
                    },
                ..
            } => size[0],
            other => panic!("{other:?}"),
        };
        all.iter().map(size).collect()
    };
    // (The first block's size is the 7 that is said last.)
    assert_eq!(sizes(&w), [4.0, 7.0]);
    let mut want = w.scene.entities[0].clone();
    for (i, x) in [(0, 5.0), (1, 8.0)] {
        let face = Dot::Of(Part::Face(0, true));
        let by = Vec3::new(0.5, 0.0, 0.0);
        take(&mut w, sel, i, face, by, &steps(0.5));
        let o = &mut want.prefab.as_mut().unwrap().overrides[0];
        let size = [x, x - 1.0, x - 1.0];
        o.blocks[i].fields[0].value = PropValue::Vec3(size);
        assert_eq!(w.scene.entities[0], want);
    }
}

/// A key written twice in a block has dots once: on the first, which is the
/// one the game reads.
#[test]
fn a_key_there_twice_has_dots_once() {
    let mut e = Entity::new("e");
    let twice = [
        ("area", PropValue::Vec3([1.0; 3])),
        ("area", PropValue::Vec3([4.0; 3])),
    ];
    e.props = guard(&twice);
    let sel: Option<&[usize]> = Some(&[0]);
    let mut w = world(vec![e.clone()]);
    assert_eq!(things_of(&w, sel, &views()[0]).len(), 1);
    let face = Dot::Of(Part::Face(0, true));
    take(&mut w, sel, 0, face, Vec3::new(0.5, 0.0, 0.0), &steps(0.5));
    e.props.as_mut().unwrap().fields[0].value = PropValue::Vec3([2.0, 1.0, 1.0]);
    assert_eq!(w.scene.entities[0], e);
}

/// Take the first dot like `dot` of the selection's thing `i` by `by`.
fn take(w: &mut World, sel: Option<&[usize]>, i: usize, dot: Dot, by: Vec3, held: &Held) -> Edit {
    let proj = view(Vec3::new(2.0, 3.0, -9.0), Vec3::new(0.0, 0.5, 0.0));
    let t = &things_of(w, sel, &proj)[i];
    let at = t.dots().into_iter().find(|(d, _)| *d == dot).unwrap().1;
    let [p, q] = [at, at + by].map(|v| proj.project(v).unwrap());
    drag(
        w,
        &mut Tools::default(),
        sel,
        &proj,
        held,
        &[p, p + (q - p) * 0.5, q],
    )
    .unwrap()
}

/// The numbers a drag writes, and that it writes no others.
#[test]
fn a_dot_writes_its_numbers_only() {
    let x = |v: f32| Vec3::new(v, 0.0, 0.0);
    let face = Dot::Of(Part::Face(0, true));
    let side = Dot::Of(Part::Radius(0, true));
    let sel: Option<&[usize]> = Some(&[0]);
    let start = ColliderComponent {
        shape: ShapeDef::Ramp {
            size: [2.0, 1.0, 1.0],
            dir: RampDirDef::NegX,
        },
        offset: [0.1, 0.5, 0.0],
        trigger: true,
        layer: Some("water".into()),
        one_way: false,
    };
    let ramp = |start: &ColliderComponent, size, offset| ColliderComponent {
        shape: ShapeDef::Ramp {
            size,
            dir: RampDirDef::NegX,
        },
        offset,
        ..start.clone()
    };
    let mut e = Entity::new("e");
    e.collider = Some(start.clone());
    let mut w = world(vec![e]);
    let edit = take(&mut w, sel, 0, face, x(0.6), &steps(0.25));
    let want = ramp(&start, [2.5, 1.0, 1.0], [0.35, 0.5, 0.0]);
    assert_eq!(edit.value, Value::Collider(want.clone()));
    assert_eq!(w.scene.entities[0].collider, Some(want.clone()));
    // Shift: the one across goes as far.
    let both = Held {
        both: true,
        ..steps(0.25)
    };
    take(&mut w, sel, 0, face, x(-0.26), &both);
    let want = ramp(&start, [2.0, 1.0, 1.0], [0.35, 0.5, 0.0]);
    assert_eq!(w.scene.entities[0].collider, Some(want));

    // Of a block, the field alone; its offset by the center; held to the
    // schema's limits. A box with no offset grows both ways.
    let mut e = Entity::new("e");
    e.props = guard(&[
        ("sight", PropValue::F32(2.0)),
        ("eyes", PropValue::Vec3([0.0, 1.0, 0.0])),
        ("area", PropValue::Vec3([1.0; 3])),
    ]);
    let mut w = world(vec![e]);
    let one = |k: &str, v: PropValue| Value::Props(0, vec![(k.to_string(), v)]);
    let edit = take(&mut w, sel, 0, side, x(0.9), &steps(0.5));
    assert_eq!(edit.value, one("sight", PropValue::F32(3.0)));
    let edit = take(&mut w, sel, 0, side, x(9.0), &steps(0.5));
    assert_eq!(edit.value, one("sight", PropValue::F32(6.0)), "its max");
    let up = Vec3::new(0.0, 0.4, 0.0);
    let edit = take(&mut w, sel, 0, Dot::Of(Part::Center), up, &steps(0.5));
    assert_eq!(edit.value, one("eyes", PropValue::Vec3([0.0, 1.5, 0.0])));
    let edit = take(&mut w, sel, 1, face, x(0.5), &steps(0.5));
    assert_eq!(edit.value, one("area", PropValue::Vec3([2.0, 1.0, 1.0])));
    let fields = &w.scene.entities[0].props.as_ref().unwrap().fields;
    assert_eq!(fields.len(), 3, "none added");
}

#[test]
fn a_light_stays_what_the_inspector_allows() {
    let sel: Option<&[usize]> = Some(&[0]);
    let mut e = Entity::new("lamp");
    e.light = Some(LightComponent {
        kind: LightKindDef::Spot {
            inner: 20.0,
            outer: 30.0,
        },
        radius: 2.0,
        intensity: 0.5,
        ..Default::default()
    });
    let mut w = world(vec![e]);
    let start = w.scene.entities[0].light.clone().unwrap();
    // It shines along +Z: the edge on the X side.
    let z = Vec3::new(0.0, 0.0, 1.0);
    let edge = |w: &World, outer: bool| {
        let dots = things_of(w, sel, &views()[0])[0].dots();
        dots.into_iter()
            .find(|(d, _)| matches!(d, Dot::Cone { outer: o, side } if *o == outer && side.x > 0.5))
            .unwrap()
    };
    let to = |w: &mut World, outer: bool, deg: f32, held: &Held| {
        let (dot, at) = edge(w, outer);
        let Dot::Cone { side, .. } = dot else {
            panic!()
        };
        let (s, c) = deg.to_radians().sin_cos();
        take(w, sel, 0, dot, (z * c + side * s) * 2.0 - at, held);
        w.scene.entities[0].light.clone().unwrap()
    };
    let cone = |inner: f32, outer: f32| LightComponent {
        kind: LightKindDef::Spot { inner, outer },
        ..start.clone()
    };
    // In steps of 15 degrees.
    assert_eq!(to(&mut w, true, 47.0, &steps(1.0)), cone(20.0, 45.0));
    // The outer takes the inner with it, which stops at the outer.
    assert_eq!(to(&mut w, true, 13.0, &steps(1.0)), cone(15.0, 15.0));
    assert_eq!(to(&mut w, false, 40.0, &Held::default()), cone(15.0, 15.0));
    assert_eq!(to(&mut w, true, -20.0, &Held::default()), cone(1.0, 1.0));
    // Its reach: whole steps, never nothing.
    let reach = |w: &mut World, by: f32| {
        let dots = things_of(w, sel, &views()[0])[0].dots();
        take(w, sel, 0, dots[0].0, z * by, &steps(0.5));
        w.scene.entities[0].light.as_ref().unwrap().radius
    };
    assert_eq!(reach(&mut w, 0.6), 2.5);
    assert_eq!(reach(&mut w, -4.0), 0.05);
}

/// Seen from the plane its cone's dot goes on, which is then a line on the
/// screen, a cone still opens and closes with the mouse.
#[test]
fn a_cone_seen_edge_on_opens() {
    let sel: Option<&[usize]> = Some(&[0]);
    let mut e = Entity::new("lamp");
    let kind = LightKindDef::Spot {
        inner: 20.0,
        outer: 30.0,
    };
    e.light = Some(LightComponent {
        kind,
        radius: 2.0,
        ..Default::default()
    });
    // It shines along +Z; the eye has the X of its axis.
    let proj = view(Vec3::new(0.0, 3.0, -9.0), Vec3::ZERO);
    for (up, more) in [(-20.0, true), (12.0, false)] {
        let mut w = world(vec![e.clone()]);
        let dots = things_of(&w, sel, &proj)[0].dots();
        let top = |d: &Dot| matches!(d, Dot::Cone { outer: true, side } if side.y > 0.5);
        let (dot, at) = *dots.iter().find(|(d, _)| top(d)).unwrap();
        let p = proj.project(at).unwrap();
        let q = p + Vec2::new(0.0, up);
        let mut tools = Tools::default();
        drag(&mut w, &mut tools, sel, &proj, &Held::default(), &[p, q]).unwrap();
        let LightKindDef::Spot { outer, .. } = w.scene.entities[0].light.as_ref().unwrap().kind
        else {
            panic!()
        };
        assert!((outer > 32.0) == more && (outer < 28.0) != more, "{outer}");
        // (By a line that touches the arc: near the mouse, not under it.)
        let dots = things_of(&w, sel, &proj)[0].dots();
        let (_, at) = dots.into_iter().find(|(d, _)| *d == dot).unwrap();
        let off = proj.project(at).unwrap() - q;
        assert!(off.length() < 6.0, "{off:?}");
    }
}

/// The Inspector's azimuth and elevation, there and back; whole steps of
/// both by the dot; the sun behind what the view looks at stays behind.
#[test]
fn the_sun_is_two_angles() {
    for a in [-170.0f32, -45.0, 0.0, 30.0, 179.0] {
        for e in [-80.0f32, 0.0, 45.0, 89.0] {
            let (b, f) = sun_angles(sun_dir(a, e));
            assert!((a - b).abs() < 0.01 && (e - f).abs() < 0.01, "{a} {e}");
        }
    }
    // Straight down, and nothing at all: numbers all the same.
    assert_eq!(sun_angles([0.0, -2.0, 0.0]).1, 90.0);
    assert!(sun_angles([0.0; 3]).0.is_finite());

    let proj = views()[0];
    for behind in [false, true] {
        let mut w = world(vec![]);
        // (The light goes from the sun: one behind shines toward the eye.)
        let azimuth = if behind { 170.0 } else { 0.0 };
        w.scene.environment.light.dir = sun_dir(azimuth, 40.0);
        w.resolve();
        let at = |w: &World| {
            let (_, at) = things_of(w, None, &proj)[0].dots()[0];
            (at, proj.project(at).unwrap())
        };
        let (from, p) = at(&w);
        assert_eq!((from - ABOUT).dot(proj.forward()) > 0.0, behind);
        assert!((p - proj.project(ABOUT).unwrap()).length() < SUN_PX * 1.2);
        let to = p + Vec2::new(25.0, 10.0);
        let mut tools = Tools::default();
        drag(&mut w, &mut tools, None, &proj, &Held::default(), &[p, to]).unwrap();
        let (now, q) = at(&w);
        assert!((q - to).length() < 1.0, "{q:?} {to:?}");
        assert_eq!((now - ABOUT).dot(proj.forward()) > 0.0, behind);
        drag(&mut w, &mut tools, None, &proj, &steps(1.0), &[q, p]).unwrap();
        let (a, e) = sun_angles(w.scene.environment.light.dir);
        let whole = |v: f32| ((v / 15.0).round() * 15.0 - v).abs() < 1e-3;
        assert!(whole(a) && whole(e), "{a} {e}");
    }
}

/// With the vertex or the surface snap the number is the one that takes the
/// dot there, steps or none.
#[test]
fn a_dot_lands_on_other_models() {
    let mut e = Entity::new("zone");
    e.collider = collides(ShapeDef::Box { size: [1.0; 3] }, [0.0; 3]);
    let wall = drawn("wall", "box", [2.3, 0.0, 0.0]);
    let sel: Option<&[usize]> = Some(&[0]);
    let proj = view(Vec3::new(-1.0, 2.0, -9.0), Vec3::new(1.0, 0.5, 0.0));
    // The wall's near side: from 1.8.
    let corner = Vec3::new(1.8, 0.5, -0.5);
    for (held, to) in [
        (
            Held {
                vertex: true,
                ..steps(0.5)
            },
            corner,
        ),
        (
            Held {
                surface: true,
                ..steps(0.5)
            },
            Vec3::new(1.95, 0.2, -0.5),
        ),
    ] {
        let mut w = world(vec![e.clone(), wall.clone()]);
        let mut tools = Tools::default();
        let p = proj.project(Vec3::new(0.5, 0.0, 0.0)).unwrap();
        let q = proj.project(to).unwrap() + Vec2::new(2.0, 1.0) * f32::from(held.vertex);
        drag(&mut w, &mut tools, sel, &proj, &held, &[p, q]).unwrap();
        let col = w.scene.entities[0].collider.as_ref().unwrap();
        let ShapeDef::Box { size } = col.shape else {
            panic!()
        };
        // Its far side stays at -0.5.
        assert!((size[0] - (to.x + 0.5)).abs() < 0.01, "{size:?} {to:?}");
        assert!((col.offset[0] + 0.5 - size[0] * 0.5).abs() < 1e-3);
        assert_eq!((size[1], size[2]), (1.0, 1.0));
        assert_eq!(tools.work.gathered, 2, "once a drag");
    }
}

/// A drag is over when what it holds is not there any more; canceled, the
/// file's numbers are back.
#[test]
fn a_dots_drag_ends_with_what_it_holds() {
    let mut a = Entity::new("a");
    a.collider = collides(ShapeDef::Sphere { radius: 1.0 }, [0.1, 0.2, 0.3]);
    let b = Entity {
        name: "b".into(),
        ..a.clone()
    };
    let proj = views()[0];
    let held = Held::default();
    let begun = || {
        let mut w = world(vec![a.clone(), b.clone()]);
        let mut tools = Tools::default();
        let dots = things_of(&w, Some(&[0]), &proj)[0].dots();
        let p = proj.project(dots[0].1).unwrap();
        let q = p + Vec2::new(30.0, 5.0);
        let sel: Option<&[usize]> = Some(&[0]);
        frame(&mut w, &mut tools, sel, &proj, holding(p, q, true), &held).unwrap();
        assert!(tools.dragging());
        (w, tools, p, q)
    };
    let on = |w: &mut World, tools: &mut Tools, sel: &[usize], p, q| {
        let was = w.scene.clone();
        let mouse = holding(p, q + Vec2::new(20.0, 0.0), false);
        let edit = frame(w, tools, Some(sel), &proj, mouse, &held);
        assert_eq!(edit.is_some(), w.scene != was);
        assert_eq!(edit.is_some(), tools.dragging());
        edit.is_some()
    };
    let (mut w, mut tools, p, q) = begun();
    assert!(on(&mut w, &mut tools, &[0], p, q), "nothing happened");
    // Another selection, its name on another entity, another number.
    let (mut w, mut tools, p, q) = begun();
    assert!(!on(&mut w, &mut tools, &[1], p, q));
    let (mut w, mut tools, p, q) = begun();
    w.scene.entities[1] = w.scene.entities[0].clone();
    w.resolve();
    assert!(!on(&mut w, &mut tools, &[1], p, q), "a copy of it");
    let (mut w, mut tools, p, q) = begun();
    let c = w.scene.entities[0].collider.clone();
    w.scene.entities.remove(0);
    w.scene.entities[0].collider = c;
    w.resolve();
    assert!(!on(&mut w, &mut tools, &[0], p, q), "deleted");
    let (mut w, mut tools, p, q) = begun();
    w.scene.entities[0].collider = a.collider.clone();
    w.resolve();
    assert!(!on(&mut w, &mut tools, &[0], p, q), "undone or reloaded");
    let (mut w, mut tools, p, q) = begun();
    w.scene.entities[0].collider = None;
    w.resolve();
    assert!(!on(&mut w, &mut tools, &[0], p, q), "removed");
    // The same scene from another file.
    let (w, mut tools, p, q) = begun();
    let other = ViewInput {
        scene_path: std::path::Path::new("scenes/other.scene.ron"),
        ..input(&w, Some(&[0]))
    };
    let (_, edit) = tools.shape(&proj, &other, ABOUT, &holding(p, q, false), &held);
    assert!(edit.is_none() && !tools.dragging());
    // An undo ends either kind of drag.
    let (_, mut tools, ..) = begun();
    tools.end();
    assert!(!tools.dragging() && tools.cancel_shape().is_none());
    // Esc.
    let (mut w, mut tools, ..) = begun();
    assert_ne!(w.scene.entities[0], a);
    tools.cancel_shape().unwrap().apply(&mut w.scene);
    assert_eq!(w.scene.entities, [a.clone(), b.clone()]);
    assert!(!tools.dragging());
}

/// The way a dot goes is from where its entity was: moved meanwhile, or its
/// parent, the drag is over. A new child of theirs ends nothing.
#[test]
fn a_dots_drag_ends_when_its_entity_moves() {
    let proj = views()[0];
    let held = Held::default();
    type Change = fn(&mut Entity);
    let changes: [(&str, Change, bool); 4] = [
        ("moved", |e| e.transform.pos[0] = 0.5, false),
        ("turned", |e| e.transform.set_rot([0.0, 20.0, 0.0]), false),
        ("stretched", |e| e.transform.scale = [2.0; 3], false),
        (
            "given a child",
            |e| e.children.push(Entity::new("new")),
            true,
        ),
    ];
    for (what, change, goes_on) in changes {
        for of in [&[0][..], &[0, 0]] {
            let mut kid = Entity::new("kid");
            kid.collider = collides(ShapeDef::Sphere { radius: 1.0 }, [0.0; 3]);
            let mut parent = Entity::new("parent");
            parent.children = vec![kid];
            let mut w = world(vec![parent]);
            let mut tools = Tools::default();
            let sel: Option<&[usize]> = Some(&[0, 0]);
            let dots = things_of(&w, sel, &proj)[0].dots();
            let p = proj.project(dots[0].1).unwrap();
            let to = p + Vec2::new(30.0, 5.0);
            frame(&mut w, &mut tools, sel, &proj, holding(p, to, true), &held).unwrap();
            assert!(tools.dragging());
            change(w.scene.get_mut(of).unwrap());
            w.resolve();
            let mouse = holding(p, to + Vec2::new(9.0, 0.0), false);
            let edit = frame(&mut w, &mut tools, sel, &proj, mouse, &held);
            assert_eq!(edit.is_some(), goes_on, "{what} {of:?}");
            assert_eq!(tools.dragging(), goes_on, "{what} {of:?}");
        }
    }
}

/// A canceled drag of a prop puts back the field it changed.
#[test]
fn a_canceled_prop_is_as_it_was() {
    let mut e = Entity::new("e");
    e.props = guard(&[
        ("sight", PropValue::F32(2.0)),
        ("eyes", PropValue::Vec3([0.0, 1.0, 0.0])),
    ]);
    let sel: Option<&[usize]> = Some(&[0]);
    let proj = views()[0];
    for part in [Part::Radius(0, true), Part::Center] {
        let mut w = world(vec![e.clone()]);
        let mut tools = Tools::default();
        let dots = things_of(&w, sel, &proj)[0].dots();
        let at = dots.iter().find(|(d, _)| *d == Dot::Of(part)).unwrap().1;
        let p = proj.project(at).unwrap();
        let mouse = holding(p, p + Vec2::new(40.0, 0.0), true);
        frame(&mut w, &mut tools, sel, &proj, mouse, &Held::default()).unwrap();
        assert_ne!(w.scene.entities[0], e);
        tools.cancel_shape().unwrap().apply(&mut w.scene);
        assert_eq!(w.scene.entities[0], e, "{part:?}");
    }
}

/// Shift pressed halfway through: the center the drag had moved goes back.
#[test]
fn both_sides_from_the_middle_of_a_drag() {
    let mut e = Entity::new("e");
    e.props = Some(PropsComponent {
        kind: "zone".into(),
        enabled: true,
        fields: vec![
            PropField::new("size", PropValue::Vec3([1.0; 3])),
            PropField::new("center", PropValue::Vec3([0.0; 3])),
        ],
    });
    let sel: Option<&[usize]> = Some(&[0]);
    let proj = view(Vec3::new(2.0, 3.0, -9.0), Vec3::new(0.0, 0.5, 0.0));
    let mut w = world(vec![e]);
    let mut tools = Tools::default();
    let [p, q] = [0.5, 1.5].map(|x| proj.project(Vec3::new(x, 0.0, 0.0)).unwrap());
    let both = Held {
        both: true,
        ..steps(0.5)
    };
    let of = |w: &World| {
        let fields = &w.scene.entities[0].props.as_ref().unwrap().fields;
        [fields[0].value.clone(), fields[1].value.clone()]
    };
    let vec3 = |x: f32, yz: f32| PropValue::Vec3([x, yz, yz]);
    frame(
        &mut w,
        &mut tools,
        sel,
        &proj,
        holding(p, q, true),
        &steps(0.5),
    );
    assert_eq!(of(&w), [vec3(2.0, 1.0), vec3(0.5, 0.0)]);
    frame(&mut w, &mut tools, sel, &proj, holding(p, q, false), &both);
    assert_eq!(of(&w), [vec3(3.0, 1.0), vec3(0.0, 0.0)]);
}

/// The dots of a collider are on the solid the physics has.
#[test]
fn the_dots_are_on_the_solid() {
    let mut w = one_of_each();
    // (Upright: a tilted box collides as its bounds, ADR 0035.)
    w.scene.entities[0].transform.rot = [0.0; 3];
    // The model's box, not around the model's origin.
    let model = w.project.models.get_mut("models/box").unwrap();
    for k in 0..3 {
        model.min[k] += 0.25 * k as f32 + 0.5;
        model.max[k] += 0.25 * k as f32 + 0.5;
    }
    w.resolve();
    for i in 0..5 {
        let sel = [0, i];
        let item = &w.resolved.items[i + 1];
        assert_eq!(item.owner, sel);
        let solid = item.collider.unwrap().world_aabb(&item.matrix);
        let all = things_of(&w, Some(&sel), &views()[0]);
        let Kind::Collider { volume, model, .. } = &all[0].kind else {
            panic!("{all:?}");
        };
        let center = volume.at(Part::Center);
        assert!(near(center, solid.center(), 1e-3), "{}", item.name);
        let v = model.as_ref().unwrap_or(volume);
        let is_box = !matches!(volume.form, Form::Ball(_) | Form::Capsule { .. });
        if is_box {
            let ends = v.lines().into_iter().flatten();
            let far = ends.fold(Vec3::ZERO, |m, p| {
                let d = p - center;
                Vec3::new(m.x.max(d.x), m.y.max(d.y), m.z.max(d.z))
            });
            assert!(near(far, solid.half(), 1e-3), "{} {far:?}", item.name);
        }
    }
}

/// The selection's items are found in the scene's order, not by reading all
/// of them: the ones of its own and of its prefab, and no child's.
#[test]
fn only_the_selections_items_are_read() {
    let mut root = Entity::new("tower");
    root.children = vec![Entity::new("eye"), Entity::new("door")];
    let mut all = Vec::new();
    for i in 0..12 {
        let mut e = Entity::new(format!("e{i}"));
        if i % 3 == 0 {
            e.prefab = Some(PrefabInstance::new("prefabs/tower"));
        }
        e.children = (0..i % 4).map(|k| Entity::new(format!("c{k}"))).collect();
        all.push(e);
    }
    let mut w = world(all);
    w.lib
        .prefabs
        .insert("prefabs/tower".into(), Prefab::new(root));
    w.resolve();
    let items = &w.resolved.items;
    let mut owners: Vec<&[usize]> = items.iter().map(|i| i.owner.as_slice()).collect();
    owners.dedup();
    assert_eq!(owners.len(), 12 + 18);
    for path in owners.into_iter().chain([&[40][..], &[]]) {
        let got: Vec<&str> = items_of(items, path)
            .iter()
            .map(|i| i.name.as_str())
            .collect();
        let want = items.iter().filter(|i| i.owner == path);
        assert_eq!(got, want.map(|i| i.name.as_str()).collect::<Vec<_>>());
    }
}

/// What is written beside the mouse is what the Inspector says.
#[test]
fn a_held_dot_says_its_number() {
    let w = one_of_each();
    let proj = views()[0];
    let says = |i: usize, thing: usize, dot: usize| {
        let t = &things_of(&w, Some(&[0, i]), &proj)[thing];
        t.text(t.dots()[dot].0)
    };
    assert_eq!(says(0, 0, 0), "X 2.00");
    assert_eq!(says(0, 0, 6), "Offset 0.20 0.50 -0.10");
    assert_eq!(says(1, 0, 0), "Radius 0.80");
    assert_eq!(says(2, 0, 0), "Height 2.00");
    assert_eq!(says(2, 0, 2), "Radius 0.40");
    assert_eq!(says(5, 0, 0), "Reach 3.00 m");
    assert_eq!(says(6, 0, 1), "Cone 35.0°");
    assert_eq!(says(6, 0, 5), "Inner 15.0°");
    assert_eq!(says(7, 0, 0), "Sees: Radius 2.00");
    assert_eq!(says(7, 1, 0), "post: 1.00 0.00 1.00");
    let mut w = world(vec![]);
    w.scene.environment.light.dir = sun_dir(30.0, 45.0);
    let t = &things_of(&w, None, &proj)[0];
    assert_eq!(t.text(Dot::Sun), "Azimuth 30.0°  Elevation 45.0°");
}
