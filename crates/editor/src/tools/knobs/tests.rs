//! The dots of the Shape tool over whole scenes, without a window: which
//! there are, that they go with the mouse, what they write and when a drag
//! on one ends. The forms' own sums are in [`super::super::volume`].

use trino_scene::schema::PropsSchema;
use trino_scene::{
    BlockOverride, Entity, Override, Prefab, PrefabInstance, PropsComponent, RampDirDef, Transform,
};

use super::super::snap::Steps;
use super::super::tests::{World, axis_views, drawn, view};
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
    (kind: "patrol", fields: [
        (key: "stops", default: Vec3s([]), max: 8.0,
         gizmo: Path(offset: "from", closed: "loop", smooth: "round")),
        (key: "from", default: Vec3((0.0, 0.0, 0.0))),
        (key: "loop", default: Bool(false)),
        (key: "round", default: Bool(false)),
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
/// The first entity selected.
const SEL: Option<&[usize]> = Some(&[0]);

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
        ..Mouse::default()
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
    one_of_each_under(Transform {
        pos: [0.5, 0.5, 0.0],
        rot: [10.0, 35.0, 5.0],
        scale: [-1.5, 1.0, 0.8],
        ..Transform::default()
    })
}

fn one_of_each_under(transform: Transform) -> World {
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
                height: 6.0,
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
        // (Clear of the other dots, from every side.)
        (
            "walk",
            PropValue::Vec3s(vec![[2.0, 0.5, 0.4], [1.4, 1.2, -0.7]]),
        ),
        ("speed", PropValue::F32(3.0)),
    ]);
    all.push(e);
    let mut e = Entity::new("zone");
    e.props = Some(block(
        "zone",
        &[
            ("size", PropValue::Vec3([2.0, 1.0, 1.5])),
            ("center", PropValue::Vec3([0.1, 0.3, 0.2])),
        ],
    ));
    all.push(e);
    let mut parent = Entity::new("parent");
    parent.transform = transform;
    parent.children = all;
    world(vec![parent])
}

/// Every dot of every kind, from three sides and along each axis: taken to
/// where its number would be another, it is there, under the mouse, and the
/// file says so. Back where it began, the file has its bits. The ones seen
/// end on stay.
#[test]
fn every_dot_goes_with_the_mouse() {
    let (mut seen, mut still, mut shared) = (0, 0, 0);
    let along = axis_views(ABOUT, 14.0).into_iter().map(|v| v.1);
    for proj in views().into_iter().chain(along) {
        let first = one_of_each();
        let mut all: Vec<Option<Vec<usize>>> = (0..9).map(|i| Some(vec![0, i])).collect();
        all.push(None);
        for sel in all {
            let sel = sel.as_deref();
            let before = things_of(&first, sel, &proj);
            assert!(!before.is_empty(), "{sel:?}");
            for (i, t) in before.iter().enumerate() {
                for (dot, at) in t.dots() {
                    let mut tools = Tools::default();
                    let held = Held::default();
                    if !t.can_go(dot, at, &proj) {
                        let p = proj.project(at).unwrap();
                        let mouse = holding(p, p + Vec2::new(9.0, 5.0), true);
                        let input = input(&first, sel);
                        let (shown, _) = tools.shape(&proj, &input, ABOUT, &mouse, &held);
                        assert!(shown.on() && shown.hot != Some((i, dot)), "{dot:?}");
                        still += 1;
                        continue;
                    }
                    // (Farther the more it goes toward the eye.)
                    let far = |all: Vec<Vec3>| {
                        let from = proj.project(at).unwrap();
                        let px = |to: Vec3| (proj.project(to).unwrap() - from).length();
                        let to = all.into_iter().find(|to| px(*to) >= 9.0);
                        to.unwrap_or_else(|| panic!("{sel:?} {dot:?}"))
                    };
                    let farther =
                        |out: Vec3| far([0.4, 0.8, 1.6, 3.2].map(|by| at + out * by).to_vec());
                    let to = match (dot, &t.kind) {
                        (Dot::Of(Part::Center) | Dot::At(_), _) => {
                            let (u, v) = across(proj.forward());
                            at + u * 0.4 - v * 0.3
                        }
                        (Dot::Of(_), Kind::Collider { volume, .. } | Kind::Prop { volume, .. }) => {
                            farther(turn::unit(at - volume.at(Part::Center)))
                        }
                        (Dot::Reach(dir), _) => farther(dir),
                        (Dot::Cone { outer, side }, Kind::Light { lit, .. }) => {
                            let LightKind::Spot {
                                dir,
                                inner: i,
                                outer: o,
                            } = lit.kind
                            else {
                                panic!("a cone of a point light");
                            };
                            let to = |a: f32| {
                                let (s, c) = a.to_radians().sin_cos();
                                lit.pos + (dir * c + side * s) * lit.radius
                            };
                            // The first angle that is far enough, either way:
                            // seen edge on, the arc turns back farther on.
                            let (now, most) = if outer {
                                (o, 90.0)
                            } else {
                                (i, o.to_degrees())
                            };
                            let now = now.to_degrees().round();
                            let near = (1..90).flat_map(|d| [now - d as f32, now + d as f32]);
                            let near = near.filter(|a| (1.0..=most).contains(a));
                            far(near.map(to).collect())
                        }
                        (Dot::Sun, Kind::Sun { about, far, .. }) => {
                            let [x, y, z] = sun_dir(-20.0, 50.0);
                            // (On the side the dot is on.)
                            let d = Vec3::new(x, y, z);
                            let front = (at - *about).dot(proj.forward()) <= 0.0;
                            let same = (d.dot(proj.forward()) >= 0.0) == front;
                            *about - d * if same { *far } else { -*far }
                        }
                        other => panic!("{other:?}"),
                    };
                    let (Some(p), Some(q)) = (proj.project(at), proj.project(to)) else {
                        panic!("{dot:?} is in view");
                    };
                    let mut w = one_of_each();
                    let mouse = holding(p, p + (q - p) * 0.5, true);
                    let (shown, edit) = tools.shape(&proj, &input(&w, sel), ABOUT, &mouse, &held);
                    let hot = shown.hot.unwrap();
                    if hot != (i, dot) {
                        // (Another thing's, at the same place: the first.)
                        let mut others = things_of(&first, sel, &proj)[hot.0].dots().into_iter();
                        let at = others.find(|d| d.0 == hot.1).unwrap().1;
                        assert!(hot.0 != i, "{sel:?} {dot:?} {hot:?}");
                        assert!((proj.project(at).unwrap() - p).length() < 2.0 * ONE_PLACE_PX);
                        shared += 1;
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
    // (68 dots, from fifteen sides.)
    assert_eq!((seen, still, shared), (962, 55, 3));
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
    // with none; the two points of a path. No speed.
    assert_eq!(count(7), [7, 1, 6, 2]);
    assert_eq!(count(8), [7], "a box and its offset");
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
    let (w, mut tools, ..) = begun();
    tools.end();
    assert!(!tools.dragging() && tools.cancel_shape(&proj, &input(&w, SEL), ABOUT).is_none());
    // Esc.
    let (mut w, mut tools, ..) = begun();
    assert_ne!(w.scene.entities[0], a);
    let was = tools.cancel_shape(&proj, &input(&w, SEL), ABOUT);
    was.unwrap().apply(&mut w.scene);
    assert_eq!(w.scene.entities, [a.clone(), b.clone()]);
    assert!(!tools.dragging());
    // Esc once it is another entity's place, or another number: nothing.
    let changes: [fn(&mut Scene); 3] = [
        |s| drop(s.entities.remove(0)),
        |s| s.entities[0].collider.as_mut().unwrap().offset[1] = 3.0,
        |s| s.entities[0].transform.pos[1] = 3.0,
    ];
    for change in changes {
        let (mut w, mut tools, ..) = begun();
        change(&mut w.scene);
        w.resolve();
        let was = tools.cancel_shape(&proj, &input(&w, SEL), ABOUT);
        assert!(was.is_none() && !tools.dragging());
    }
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

/// A canceled drag puts back the file's numbers, the odd ones too.
#[test]
fn a_canceled_drag_leaves_the_files_bits() {
    let prop = |sight: f32| {
        let mut e = Entity::new("e");
        e.props = guard(&[
            ("sight", PropValue::F32(sight)),
            ("eyes", PropValue::Vec3([0.0, 1.0, 9.0])),
        ]);
        e
    };
    let solid = |shape: ShapeDef| {
        let mut e = Entity::new("e");
        e.collider = collides(shape, [0.0, 1.0, 0.123_456_7]);
        e
    };
    let capsule = ShapeDef::Capsule {
        radius: 1.0,
        height: 0.5,
    };
    let size = [-2.0, 1.234_567_8, 2.0];
    let proj = views()[0];
    for e in [
        prop(2.0),
        prop(-2.0),
        solid(ShapeDef::Sphere { radius: -2.0 }),
        solid(ShapeDef::Box { size }),
        solid(capsule),
    ] {
        let mut w = world(vec![e.clone()]);
        let dots = things_of(&w, SEL, &proj)[0].dots();
        for (dot, at) in dots {
            let mut tools = Tools::default();
            let p = proj.project(at).unwrap();
            // (One of the two ways changes something: a capsule as short as
            // its caps takes them no nearer.)
            let mut changed = false;
            for (i, way) in [(0, 40.0), (1, -30.0)] {
                let mouse = holding(p, p + Vec2::new(way, way * 0.5), i == 0);
                frame(&mut w, &mut tools, SEL, &proj, mouse, &Held::default());
                changed |= w.scene.entities[0] != e;
            }
            assert!(changed, "{dot:?}");
            let was = tools.cancel_shape(&proj, &input(&w, SEL), ABOUT);
            was.unwrap().apply(&mut w.scene);
            w.resolve();
            assert_eq!(w.scene.entities[0], e, "{dot:?}");
        }
    }
}

/// In a view along an axis the two ends of that axis are over the center on
/// the screen, or some pixels from it. A press there takes the offset,
/// whichever way the mouse then goes, and moves it square to the view.
#[test]
fn the_offset_is_taken_in_every_axis_view() {
    // (Upright, and with its X where the world's Z is.)
    for turned in [0.0, 90.0] {
        let mut w = one_of_each_under(Transform {
            pos: [0.5, 0.5, 0.0],
            rot: [0.0, turned, 0.0],
            ..Transform::default()
        });
        let first = w.scene.clone();
        for ((axis, proj), i) in axis_views(ABOUT, 12.0)
            .into_iter()
            .flat_map(|v| [0, 1, 2, 3, 4, 7, 8].map(|i| (v, i)))
        {
            let path = [0, i];
            let sel = Some(&path[..]);
            w.scene = first.clone();
            w.resolve();
            let volume = |w: &World| match &things_of(w, sel, &proj)[0].kind {
                Kind::Collider { volume, .. } | Kind::Prop { volume, .. } => *volume,
                other => panic!("{other:?}"),
            };
            let was = volume(&w);
            let at = was.at(Part::Center);
            let own = if turned == 90.0 { 2 - axis } else { axis };
            for k in 0..36 {
                let way = Vec2::angled((k as f32 * 10.0).to_radians());
                let from =
                    proj.project(at).unwrap() + way.rot90() * if k % 2 == 0 { 0.0 } else { 3.0 };
                w.scene = first.clone();
                w.resolve();
                let mut tools = Tools::default();
                let path = [from, from + way * 7.0, from + way * 40.0];
                let what = format!("{i} from {axis}, {k}");
                let edit = drag(&mut w, &mut tools, sel, &proj, &Held::default(), &path);
                assert!(edit.is_some(), "{what}");
                let now = volume(&w);
                assert_eq!(now.form, was.form, "{what}");
                assert_eq!(
                    now.center[own].to_bits(),
                    was.center[own].to_bits(),
                    "{what}"
                );
                let gone = proj.project(now.at(Part::Center)).unwrap() - proj.project(at).unwrap();
                assert!((gone - way * 40.0).length() < 1.0, "{what}: {gone:?}");
            }
        }
    }
}

/// With no offset there are only the two ends in the middle: a press there is
/// on a dot, and moves nothing.
#[test]
fn a_dot_seen_end_on_stays() {
    let mut e = Entity::new("e");
    e.props = guard(&[("area", PropValue::Vec3([2.0; 3]))]);
    let w = world(vec![e]);
    for (axis, proj) in axis_views(Vec3::ZERO, 12.0) {
        for off in [0.0, 3.0] {
            let mut tools = Tools::default();
            let p = proj.project(Vec3::ZERO).unwrap() + Vec2::new(off, 0.0);
            let mouse = holding(p, p + Vec2::new(9.0, 40.0), true);
            let input = input(&w, SEL);
            let held = Held::default();
            let (shown, edit) = tools.shape(&proj, &input, ABOUT, &mouse, &held);
            assert!(shown.on() && shown.hot.is_none(), "from {axis}");
            assert!(edit.is_none() && !tools.dragging(), "from {axis}");
        }
    }
}

/// A size of zero has all its dots at one place: the way the mouse goes says
/// which is meant, and the offset is what is left. The same when the button
/// was held a while first.
#[test]
fn dots_at_one_place_go_the_mouses_way() {
    let mut ball = Entity::new("ball");
    ball.props = guard(&[
        ("sight", PropValue::F32(0.0)),
        ("eyes", PropValue::Vec3([0.0, 1.0, 0.0])),
    ]);
    let mut flat = Entity::new("flat");
    let size = PropValue::Vec3([4.0, 0.0, 4.0]);
    let center = PropValue::Vec3([0.0, 1.0, 0.0]);
    flat.props = Some(block("zone", &[("size", size), ("center", center)]));
    // From the front, X to the right.
    let proj = view(Vec3::new(0.0, 1.0, -9.0), Vec3::new(0.0, 1.0, 0.0));
    let p = proj.project(Vec3::new(0.0, 1.0, 0.0)).unwrap();
    let right = proj.project(Vec3::new(1.0, 1.0, 0.0)).unwrap() - p;
    assert!(right.x > 20.0 && right.y.abs() < 0.1);
    for (e, way, opens) in [
        (&ball, Vec2::new(40.0, 6.0), true),
        (&ball, Vec2::new(-40.0, -6.0), true),
        (&ball, Vec2::new(3.0, 40.0), true),
        (&ball, Vec2::new(3.0, -40.0), true),
        (&ball, Vec2::new(30.0, 30.0), false),
        (&ball, Vec2::new(-30.0, 25.0), false),
        (&flat, Vec2::new(5.0, -40.0), true),
        (&flat, Vec2::new(5.0, 40.0), true),
        (&flat, Vec2::new(40.0, 5.0), false),
        (&flat, Vec2::new(-40.0, 5.0), false),
    ] {
        for waits in [false, true] {
            let mut w = world(vec![e.clone()]);
            let mut tools = Tools::default();
            let held = Held::default();
            if waits {
                for (i, by) in [0.0, 0.05].into_iter().enumerate() {
                    let mouse = holding(p, p + way * by, i == 0);
                    let edit = frame(&mut w, &mut tools, SEL, &proj, mouse, &held);
                    assert!(edit.is_none() && tools.dragging(), "not said yet");
                }
            }
            for (i, by) in [0.2, 1.0].into_iter().enumerate() {
                let mouse = holding(p, p + way * by, i == 0 && !waits);
                frame(&mut w, &mut tools, SEL, &proj, mouse, &held).unwrap();
            }
            let was = &e.props.as_ref().unwrap().fields;
            let now = &w.scene.entities[0].props.as_ref().unwrap().fields;
            assert_eq!(now[0] != was[0], opens, "{} {way:?}", e.name);
            // (A face takes the center along.)
            let moves = !opens || e.name == "flat";
            assert_eq!(now[1] != was[1], moves, "{} {way:?}", e.name);
        }
    }
}

/// Each field of a gizmo keeps its own range, and a size without one is
/// never under nothing.
#[test]
fn each_field_has_its_own_limits() {
    let up = |y: f32| Vec3::new(0.0, y, 0.0);
    let mut e = Entity::new("e");
    e.props = guard(&[
        ("sight", PropValue::F32(2.0)),
        ("eyes", PropValue::Vec3([0.0, 1.0, 0.0])),
    ]);
    let mut w = world(vec![e]);
    let vec3 = |k: &str, v: [f32; 3]| (k.to_string(), PropValue::Vec3(v));
    let center = Dot::Of(Part::Center);
    let edit = take(&mut w, SEL, 0, center, up(2.6), &steps(0.1));
    let Value::Props(0, eyes) = &edit.value else {
        panic!("{edit:?}")
    };
    // (It goes in the plane of the screen, so the others change as well.)
    assert!(
        matches!(eyes[..], [(ref k, PropValue::Vec3([_, y, _]))] if k == "eyes" && y == 3.0),
        "{eyes:?}"
    );

    let mut e = Entity::new("e");
    let fields = [
        ("size", PropValue::Vec3([1.0; 3])),
        ("center", PropValue::Vec3([0.0; 3])),
    ];
    e.props = Some(block("zone", &fields));
    let mut w = world(vec![e]);
    let top = Dot::Of(Part::Face(1, true));
    let edit = take(&mut w, SEL, 0, top, up(-2.5), &steps(0.5));
    let want = vec![
        vec3("size", [1.0, 0.0, 1.0]),
        vec3("center", [0.0, -0.5, 0.0]),
    ];
    assert_eq!(edit.value, Value::Props(0, want));
}

/// A variant's scale is the look of one platform: the collider is where it
/// was, and so are its dots, the entity's own and those of a prefab's part.
#[test]
fn a_variants_scale_moves_no_dot() {
    let shape = ShapeDef::Box {
        size: [1.0, 2.0, 3.0],
    };
    let dots = |own: bool, stretched: bool| {
        let mut e = Entity::new("e").at([1.0, 0.0, 0.0]);
        e.transform.scale = [2.0, 1.0, 0.5];
        e.collider = collides(shape.clone(), [0.5, 0.0, 0.0]);
        if stretched {
            e.platforms.pc = Some(trino_scene::Variant {
                scale: Some([3.0, 3.0, 0.1]),
                ..Default::default()
            });
        }
        let mut w = world(vec![]);
        if own {
            w.scene.entities = vec![e];
        } else {
            let mut root = Entity::new("root");
            root.children = vec![e.clone()];
            let mut over: Override = ron::from_str(r#"(target: "e")"#).unwrap();
            over.collider = e.collider.map(ColliderOverride::Replace);
            over.transform.scale = Some([1.5, 1.0, 1.0]);
            let mut instance = PrefabInstance::new("prefabs/p");
            instance.overrides = vec![over];
            let mut e = Entity::new("here");
            e.prefab = Some(instance);
            w.lib.prefabs.insert("prefabs/p".into(), Prefab::new(root));
            w.scene.entities = vec![e];
        }
        w.resolve();
        let item = w.resolved.items.last().unwrap();
        let solid = item.collider.unwrap().world_aabb(&item.matrix);
        let all = things_of(&w, SEL, &views()[0]);
        assert_eq!(all.len(), 1);
        let dots = all[0].dots();
        assert!(near(
            dots[0].1,
            solid.center() + Vec3::new(solid.half().x, 0.0, 0.0),
            1e-4
        ));
        dots
    };
    for own in [true, false] {
        for (a, b) in dots(own, true).into_iter().zip(dots(own, false)) {
            assert!(a.0 == b.0 && near(a.1, b.1, 1e-4), "{a:?} {b:?}");
        }
    }
}

/// Where only colliders are drawn a dot lands on the others', not on the one
/// it is of.
#[test]
fn a_dot_does_not_land_on_its_own_collider() {
    let cube = ShapeDef::Box { size: [1.0; 3] };
    let mut e = Entity::new("zone");
    e.collider = collides(cube.clone(), [0.0; 3]);
    let mut wall = Entity::new("wall").at([2.3, 0.0, 0.0]);
    wall.collider = collides(cube, [0.0; 3]);
    let proj = view(Vec3::new(-1.0, 2.0, -9.0), Vec3::new(1.0, 0.5, 0.0));
    let px = |x: f32, y: f32, z: f32| proj.project(Vec3::new(x, y, z)).unwrap();
    let width = |to: Pos2, held: Held| {
        let mut w = world(vec![e.clone(), wall.clone()]);
        let mut tools = Tools {
            look: super::super::Look::Colliders,
            ..Tools::default()
        };
        let path = [px(0.5, 0.0, 0.0), to];
        drag(&mut w, &mut tools, SEL, &proj, &held, &path).unwrap();
        match w.scene.entities[0].collider.as_ref().unwrap().shape {
            ShapeDef::Box { size } => size[0],
            _ => panic!(),
        }
    };
    let on = |vertex: bool| Held {
        vertex,
        surface: !vertex,
        ..Held::default()
    };
    for vertex in [true, false] {
        // Over its own near side, and a corner of it: as with no snap.
        let own = if vertex {
            px(-0.5, 0.5, -0.5) + Vec2::new(2.0, 1.0)
        } else {
            px(0.1, 0.2, -0.5)
        };
        assert_eq!(width(own, on(vertex)), width(own, Held::default()));
        // Over the wall's: there.
        let to = if vertex {
            px(1.8, 0.5, -0.5)
        } else {
            px(1.95, 0.2, -0.5)
        };
        let want = if vertex { 2.3 } else { 2.45 };
        assert!((width(to, on(vertex)) - want).abs() < 0.01);
    }
}

/// A light past what the Inspector allows goes from what it draws.
#[test]
fn an_odd_light_goes_from_what_it_draws() {
    let lamp = |radius: f32, inner: f32, outer: f32| {
        let mut e = Entity::new("lamp");
        e.light = Some(LightComponent {
            kind: LightKindDef::Spot { inner, outer },
            radius,
            ..Default::default()
        });
        let t = things_of(&world(vec![e]), SEL, &views()[0]).remove(0);
        assert!(matches!(t.kind, Kind::Light { .. }));
        t
    };
    let now = |t: Thing| match t.kind {
        Kind::Light { def, .. } => match def.kind {
            LightKindDef::Spot { inner, outer } => (def.radius, inner, outer),
            LightKindDef::Point => panic!(),
        },
        other => panic!("{other:?}"),
    };
    let off = Snap::default();
    let reach = |t: &Thing, by: f32| {
        let (dot, at) = t.dots()[0];
        now(t.dragged(dot, at + Vec3::new(0.0, 0.0, by), &off, false)).0
    };
    let far = lamp(2000.0, 20.0, 30.0);
    assert_eq!((reach(&far, -0.5), reach(&far, 0.5)), (1999.5, 2000.0));
    let long = lamp(1.234_567_8, 20.0, 30.0);
    assert_eq!(reach(&long, 0.0), 1.234_567_8);
    // One that reaches nowhere: only its reach, which opens it.
    for radius in [0.0, -1.0] {
        let none = lamp(radius, 20.0, 30.0);
        assert_eq!(none.dots().len(), 1);
        assert_eq!((reach(&none, 0.0), reach(&none, 0.5)), (radius, 0.5));
    }
    // Cones: drawn to 90 degrees, and the inner no wider than the outer.
    let cone = |t: &Thing, outer: bool, deg: f32| {
        let wanted = |d: &Dot| matches!(d, Dot::Cone { outer: o, .. } if *o == outer);
        let (dot, _) = t.dots().into_iter().find(|(d, _)| wanted(d)).unwrap();
        let Dot::Cone { side, .. } = dot else {
            panic!()
        };
        let (s, c) = deg.to_radians().sin_cos();
        let to = Vec3::new(0.0, 0.0, 1.0) * c + side * s;
        // (In hundredths of a degree.)
        let (_, inner, outer) = now(t.dragged(dot, to, &off, false));
        (inner, outer)
    };
    let wide = lamp(1.0, 20.0, 120.0);
    assert_eq!(cone(&wide, true, 80.0), (20.0, 80.0));
    assert_eq!(cone(&wide, true, 100.0), (20.0, 90.0));
    assert_eq!(cone(&wide, false, 100.0), (90.0, 120.0));
    assert_eq!(cone(&lamp(1.0, 0.1, 0.5), true, 0.6), (0.1, 0.6));
    assert_eq!(cone(&lamp(1.0, 50.0, 40.0), false, 60.0), (40.0, 40.0));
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
    assert_eq!(says(2, 0, 0), "Height 6.00");
    assert_eq!(says(2, 0, 2), "Radius 0.40");
    assert_eq!(says(5, 0, 0), "Reach 3.00 m");
    assert_eq!(says(6, 0, 1), "Cone 35.0°");
    assert_eq!(says(6, 0, 5), "Inner 15.0°");
    assert_eq!(says(7, 0, 0), "Sees: Radius 2.00");
    assert_eq!(says(7, 1, 0), "post: 1.00 0.00 1.00");
    assert_eq!(says(7, 3, 1), "walk 1: 1.40 1.20 -0.70");
    let mut w = world(vec![]);
    w.scene.environment.light.dir = sun_dir(30.0, 45.0);
    let t = &things_of(&w, None, &proj)[0];
    assert_eq!(t.text(Dot::Sun), "Azimuth 30.0°  Elevation 45.0°");
}

const RIGHT_ANGLE: [[f32; 3]; 3] = [[0.0; 3], [2.0, 0.0, 0.0], [2.0, 0.0, 2.0]];

/// Stops along a right angle, `from` metres along X.
fn patrol(from: f32, closed: bool) -> PropsComponent {
    block(
        "patrol",
        &[
            ("stops", PropValue::Vec3s(RIGHT_ANGLE.to_vec())),
            ("from", PropValue::Vec3([from, 0.0, 0.0])),
            ("loop", PropValue::Bool(closed)),
        ],
    )
}

/// The points of each path with dots, and whether it is closed.
fn paths(w: &World) -> Vec<(Points, bool)> {
    let all = things_of(w, SEL, &views()[0]).into_iter();
    let path = |t: Thing| match t.kind {
        Kind::Path { points, .. } => Some((points.clone(), points.closed)),
        _ => None,
    };
    all.filter_map(path).collect()
}

fn stops(p: &PropsComponent) -> Vec<[f32; 3]> {
    match p.get("stops") {
        Some(PropValue::Vec3s(l)) => l.clone(),
        other => panic!("{other:?}"),
    }
}

/// The keys held with the mouse.
#[derive(Clone, Copy, PartialEq)]
enum Keys {
    None,
    Shift,
    Ctrl,
}

fn with_keys(mouse: Mouse, keys: Keys) -> Mouse {
    Mouse {
        adds: keys == Keys::Shift,
        removes: keys == Keys::Ctrl,
        ..mouse
    }
}

/// A click at `at`: down in one frame, up in the next. What the tool showed
/// with the button down, and the edit.
fn click(w: &mut World, proj: &Proj, held: &Held, at: Pos2, keys: Keys) -> (Shown, Option<Edit>) {
    let mut tools = Tools::default();
    let down = with_keys(holding(at, at, false), keys);
    let (shown, edit) = tools.shape(proj, &input(w, SEL), ABOUT, &down, held);
    assert!(edit.is_none() && !tools.dragging(), "only the button down");
    let up = Mouse {
        over: Some(at),
        at: Some(at),
        clicked: true,
        ..Mouse::default()
    };
    let edit = frame(w, &mut tools, SEL, proj, with_keys(up, keys), held);
    assert!(!tools.dragging());
    (shown, edit)
}

/// A drag from `p` through `q` with keys held; the button is still down.
fn hold(w: &mut World, proj: &Proj, held: &Held, [p, q]: [Pos2; 2], keys: Keys) -> Tools {
    let mut tools = Tools::default();
    for (i, at) in [p + (q - p) * 0.5, q].into_iter().enumerate() {
        let mouse = with_keys(holding(p, at, i == 0), keys);
        let edit = frame(w, &mut tools, SEL, proj, mouse, held);
        assert_eq!(edit.is_some(), tools.dragging());
    }
    tools
}

/// Every block with a path has its own: around its own offset, closed as it
/// says, two of a kind too. A point moved, put in or taken out is written in
/// the block it is of, and nowhere else.
#[test]
fn each_blocks_path_is_its_own() {
    let proj = views()[0];
    let held = steps(0.5);
    let mut e = Entity::new("e");
    let plain = block("nobody", &[("stops", PropValue::Vec3s(vec![[9.0; 3]]))]);
    e.set_blocks(vec![patrol(-3.0, false), plain, patrol(1.0, true)]);
    let px = |w: &World, path: usize, segment: usize, t: f32| {
        let at = paths(w)[path].0.path().point(segment, t).unwrap();
        proj.project(at).unwrap()
    };
    for (path, block) in [(0, 0), (1, 2)] {
        let fresh = world(vec![e.clone()]);
        let all = paths(&fresh);
        let seen: Vec<_> = all.iter().map(|(p, closed)| (p.at(0).x, *closed)).collect();
        assert_eq!(seen, [(-3.0, false), (1.0, true)]);
        let becomes = |w: &World, want: Vec<[f32; 3]>| {
            let mut all = e.clone();
            let fields = &mut all.blocks_mut().nth(block).unwrap().fields;
            fields[0].value = PropValue::Vec3s(want);
            assert_eq!(w.scene.entities[0], all, "block {block}");
        };
        let [a, b, c] = RIGHT_ANGLE;
        // Moved, half a metre along X.
        let mut w = world(vec![e.clone()]);
        let to = all[path].0.at(1) + Vec3::new(0.5, 0.0, 0.0);
        let way = [px(&w, path, 1, 0.0), proj.project(to).unwrap()];
        drop(hold(&mut w, &proj, &held, way, Keys::None));
        becomes(&w, vec![a, [2.5, 0.0, 0.0], c]);
        // Put in on its second segment, and taken out again.
        let mut w = world(vec![e.clone()]);
        let at = px(&w, path, 1, 0.5);
        click(&mut w, &proj, &held, at, Keys::Shift).1.unwrap();
        let now = stops(w.scene.entities[0].blocks().nth(block).unwrap());
        assert_eq!((now.len(), &now[..2], now[3]), (4, &[a, b][..], c));
        assert!((now[2][2] - 1.0).abs() < 0.01, "{now:?}");
        becomes(&w, now);
        let at = px(&w, path, 2, 0.0);
        click(&mut w, &proj, &held, at, Keys::Ctrl).1.unwrap();
        assert!(w.scene.entities[0] == e, "as it was, to the bit");
    }
    // The way back to the first point is a segment of the closed one alone.
    for (path, block, segments) in [(0, 0, 2), (1, 2, 3)] {
        let mut w = world(vec![e.clone()]);
        assert_eq!(paths(&w)[path].0.path().segments(), segments);
        let p = &paths(&w)[path].0;
        let middle = (p.at(0) + p.at(2)) * 0.5;
        let at = proj.project(middle).unwrap();
        let edit = click(&mut w, &proj, &held, at, Keys::Shift).1;
        assert_eq!(edit.is_some(), segments == 3);
        let now = stops(w.scene.entities[0].blocks().nth(block).unwrap());
        assert_eq!(now.len(), 3 + usize::from(segments == 3));
        assert_eq!(now[..3], RIGHT_ANGLE);
    }
}

/// An instance's own points, in its `props` and in its `blocks`, are changed
/// there, and of a key written twice the one that counts: the last of an
/// instance, the first of a block. Its prefab's points have no dots.
#[test]
fn an_instances_path_is_written_in_its_override() {
    let proj = views()[0];
    let held = Held::default();
    let mut root = Entity::new("tower");
    root.set_blocks(vec![patrol(-3.0, true), patrol(1.0, true)]);
    let of = |x: f32| {
        let far = |[a, b, c]: [f32; 3]| [a + x, b, c];
        PropField::new("stops", PropValue::Vec3s(RIGHT_ANGLE.map(far).to_vec()))
    };
    let mut e = Entity::new("here");
    let mut instance = PrefabInstance::new("prefabs/tower");
    instance.overrides = vec![Override {
        props: vec![of(5.0), of(0.25)],
        blocks: vec![BlockOverride {
            kind: "patrol".into(),
            nth: 1,
            fields: vec![
                of(6.0),
                of(0.5),
                PropField::new("loop", PropValue::Bool(false)),
            ],
            ..Default::default()
        }],
        ..Default::default()
    }];
    e.prefab = Some(instance);
    let begun = |e: &Entity| {
        let mut w = world(vec![e.clone()]);
        let prefab = Prefab::new(root.clone());
        w.lib.prefabs.insert("prefabs/tower".into(), prefab);
        w.resolve();
        w
    };
    let w = begun(&e);
    let mut seen: Vec<_> = paths(&w).iter().map(|(p, c)| (p.at(0).x, *c)).collect();
    seen.sort_by(|a, b| a.0.total_cmp(&b.0));
    // (Around the prefab's offsets; the second is open here.)
    assert_eq!(seen, [(-2.75, true), (1.5, false)]);
    for (x, block) in [(-2.75, None), (1.5, Some(0))] {
        let mut w = begun(&e);
        let all = paths(&w);
        let p = &all.iter().find(|(p, _)| p.at(0).x == x).unwrap().0;
        let at = proj.project(p.at(1)).unwrap();
        click(&mut w, &proj, &held, at, Keys::Ctrl).1.unwrap();
        let mut want = e.clone();
        let o = &mut want.prefab.as_mut().unwrap().overrides[0];
        let fields = match block {
            None => &mut o.props,
            Some(k) => &mut o.blocks[k].fields,
        };
        let PropValue::Vec3s(points) = &mut fields[1].value else {
            panic!()
        };
        points.remove(1);
        assert_eq!(w.scene.entities[0], want, "{block:?}");
    }
    let mut plain = e.clone();
    plain.prefab.as_mut().unwrap().overrides.clear();
    assert!(paths(&begun(&plain)).is_empty());
    let mut twice = patrol(0.0, false);
    twice.fields.push(of(4.0));
    let mut e = Entity::new("e");
    e.set_blocks(vec![twice]);
    let mut w = world(vec![e.clone()]);
    let at = proj.project(paths(&w)[0].0.at(0)).unwrap();
    click(&mut w, &proj, &held, at, Keys::Ctrl).1.unwrap();
    let want = PropValue::Vec3s(RIGHT_ANGLE[1..].to_vec());
    e.blocks_mut().next().unwrap().fields[0].value = want;
    assert_eq!(w.scene.entities[0], e);
}

/// One path and a collider whose offset is away from it.
fn one_path() -> World {
    let mut e = Entity::new("e");
    e.collider = collides(ShapeDef::Sphere { radius: 0.5 }, [-3.0, 0.0, 0.0]);
    e.set_blocks(vec![patrol(0.0, false)]);
    world(vec![e])
}

/// With Shift a press on the line puts a point in, which goes with the mouse;
/// where it began, it is on the line. Esc takes it out again.
#[test]
fn shift_puts_a_point_in() {
    let proj = views()[0];
    let held = Held::default();
    let first = one_path();
    let path = &paths(&first)[0].0;
    let line = |t: f32| proj.project(path.path().point(0, t).unwrap()).unwrap();
    let now = |w: &World| stops(w.scene.entities[0].blocks().next().unwrap());

    // A click: on the line, and said so while the button is down.
    let mut w = one_path();
    let (shown, edit) = click(&mut w, &proj, &held, line(0.5), Keys::Shift);
    assert!(shown.on() && edit.is_some());
    let (thing, dot, _) = shown.new.unwrap();
    assert_eq!(shown.things[thing].point(dot), "stops 1", "what it will be");
    let at = now(&w)[1];
    assert_eq!((now(&w).len(), at[1], at[2]), (4, 0.0, 0.0));
    assert!((at[0] - 1.0).abs() < 0.01, "{at:?}");

    // A drag: the new one is where the mouse is; back where it began, on the
    // line; canceled, the file's points.
    let mut w = one_path();
    let (p, q) = (line(0.5), line(0.5) + Vec2::new(12.0, 40.0));
    let mut tools = hold(&mut w, &proj, &held, [p, q], Keys::Shift);
    assert!(tools.dragging());
    assert_eq!((now(&w).len(), now(&w)[0]), (4, RIGHT_ANGLE[0]));
    assert_eq!(now(&w)[2..], RIGHT_ANGLE[1..]);
    let is = proj.project(paths(&w)[0].0.at(1)).unwrap();
    assert!((is - q).length() < 0.5, "{is:?} {q:?}");
    // (Shift let go meanwhile: it is a drag like any other.)
    let back = holding(p, p, false);
    frame(&mut w, &mut tools, SEL, &proj, back, &held).unwrap();
    assert_eq!(now(&w)[1], at);
    let was = tools.cancel_shape(&proj, &input(&w, SEL), ABOUT);
    was.unwrap().apply(&mut w.scene);
    assert!(w.scene == first.scene && !tools.dragging());

    // In steps from the line, or on the grid at once.
    let mut w = one_path();
    drop(hold(&mut w, &proj, &steps(0.5), [p, q], Keys::Shift));
    let by = (f64::from(now(&w)[1][0]) - f64::from(at[0])) / 0.5;
    assert!((by - by.round()).abs() < 1e-3 && now(&w)[1] != at, "{by}");
    let mut grid = steps(0.75);
    grid.snap.steps.grid = true;
    let mut w = one_path();
    click(&mut w, &proj, &grid, line(0.5), Keys::Shift);
    assert_eq!(now(&w)[1], [0.75, 0.0, 0.0]);

    // A point is there already: it is that one that goes, and a click on it
    // does nothing. Off the line, or without Shift, nothing is taken.
    let dot = proj.project(path.at(1)).unwrap();
    let mut w = one_path();
    let (shown, edit) = click(&mut w, &proj, &held, dot, Keys::Shift);
    assert!(shown.on() && shown.new.is_none() && edit.is_none());
    drop(hold(
        &mut w,
        &proj,
        &held,
        [dot, dot + Vec2::new(0.0, 30.0)],
        Keys::Shift,
    ));
    assert_eq!(now(&w).len(), 3);
    assert!(now(&w)[1] != RIGHT_ANGLE[1]);
    for (at, keys) in [
        (line(0.5) + Vec2::new(0.0, -20.0), Keys::Shift),
        (line(0.5), Keys::None),
        (line(0.5), Keys::Ctrl),
    ] {
        let mut w = one_path();
        let (shown, edit) = click(&mut w, &proj, &held, at, keys);
        assert!(!shown.on() && shown.new.is_none() && edit.is_none());
        assert!(!hold(&mut w, &proj, &held, [at, q], keys).dragging());
        assert!(w.scene == first.scene);
    }
}

/// Ctrl + click takes a point out, and Delete the one under the mouse, held
/// or not; down to none. A drag with Ctrl moves, and other dots stay.
#[test]
fn ctrl_and_delete_take_a_point_out() {
    let proj = views()[0];
    let held = Held::default();
    let now = |w: &World| stops(w.scene.entities[0].blocks().next().unwrap());
    let dot = |w: &World, i: usize| proj.project(paths(w)[0].0.at(i)).unwrap();
    let delete = |at: Pos2| Mouse {
        over: Some(at),
        at: Some(at),
        delete: true,
        ..Mouse::default()
    };
    let without = |i: usize| {
        let mut all = RIGHT_ANGLE.to_vec();
        all.remove(i);
        all
    };
    for i in 0..3 {
        let mut w = one_path();
        let at = dot(&w, i);
        let (shown, edit) = click(&mut w, &proj, &held, at, Keys::Ctrl);
        assert!(shown.goes && shown.on() && edit.is_some());
        let (thing, dot) = shown.hot.unwrap();
        assert_eq!(shown.things[thing].point(dot), format!("stops {i}"));
        assert_eq!(now(&w), without(i));

        let mut w = one_path();
        let mut tools = Tools::default();
        let (shown, edit) = tools.shape(&proj, &input(&w, SEL), ABOUT, &delete(at), &held);
        assert!(shown.deleted());
        edit.unwrap().apply(&mut w.scene);
        assert_eq!(now(&w), without(i));
    }
    // The last ones too.
    let mut w = one_path();
    for left in [2, 1, 0] {
        let at = dot(&w, 0);
        click(&mut w, &proj, &held, at, Keys::Ctrl).1.unwrap();
        assert_eq!(now(&w), RIGHT_ANGLE[3 - left..]);
    }
    assert_eq!(things_of(&w, SEL, &proj)[1].dots().len(), 0);

    // With Ctrl a drag is a drag, and a click without it is nothing.
    let mut w = one_path();
    let at = dot(&w, 1);
    drop(hold(
        &mut w,
        &proj,
        &held,
        [at, at + Vec2::new(0.0, 30.0)],
        Keys::Ctrl,
    ));
    assert_eq!(now(&w).len(), 3);
    assert!(now(&w)[1] != RIGHT_ANGLE[1]);
    // (Nor does it say that it deletes.)
    let (w, mut tools) = (one_path(), Tools::default());
    let mouse = holding(at, at + Vec2::new(0.0, 30.0), true);
    let mouse = with_keys(mouse, Keys::Ctrl);
    let (shown, _) = tools.shape(&proj, &input(&w, SEL), ABOUT, &mouse, &held);
    assert!(tools.dragging() && shown.hot.is_some() && !shown.goes);
    let mut w = one_path();
    assert!(click(&mut w, &proj, &held, at, Keys::None).1.is_none());

    // Delete with a point held: the drag is over, and the point is out.
    let mut w = one_path();
    let q = at + Vec2::new(0.0, 30.0);
    let mut tools = hold(&mut w, &proj, &held, [at, q], Keys::None);
    let mouse = Mouse {
        delete: true,
        ..holding(at, q, false)
    };
    frame(&mut w, &mut tools, SEL, &proj, mouse, &held).unwrap();
    assert!(!tools.dragging());
    assert_eq!(now(&w), without(1));

    // On a collider's dot, and on the line, neither is for a point.
    let mut w = one_path();
    let ball = things_of(&w, SEL, &proj)[0].dots()[0].1;
    let line = paths(&w)[0].0.path().point(0, 0.5).unwrap();
    for at in [ball, line].map(|at| proj.project(at).unwrap()) {
        let (shown, edit) = click(&mut w, &proj, &held, at, Keys::Ctrl);
        assert!(!shown.goes && edit.is_none());
        let mut tools = Tools::default();
        let (shown, edit) = tools.shape(&proj, &input(&w, SEL), ABOUT, &delete(at), &held);
        assert!(!shown.deleted() && edit.is_none());
    }
}

/// The drag of a point is over when its path is not the one it left: another
/// point changed, or whether it is closed.
#[test]
fn a_points_drag_ends_with_its_path() {
    let proj = views()[0];
    let held = Held::default();
    type Change = fn(&mut Vec<PropField>);
    let changes: [(Change, bool); 4] = [
        (|_| {}, true),
        (
            |f| f[0].value = PropValue::Vec3s(RIGHT_ANGLE.to_vec()),
            false,
        ),
        (|f| f[2].value = PropValue::Bool(true), false),
        (|f| f[1].value = PropValue::Vec3([0.0, 1.0, 0.0]), false),
    ];
    for (change, goes_on) in changes {
        let mut w = one_path();
        let p = proj.project(paths(&w)[0].0.at(1)).unwrap();
        let q = p + Vec2::new(30.0, 10.0);
        let mut tools = hold(&mut w, &proj, &held, [p, q], Keys::None);
        assert!(tools.dragging());
        change(&mut w.scene.entities[0].blocks_mut().next().unwrap().fields);
        w.resolve();
        let mouse = holding(p, q + Vec2::new(9.0, 0.0), false);
        let edit = frame(&mut w, &mut tools, SEL, &proj, mouse, &held);
        assert_eq!((edit.is_some(), tools.dragging()), (goes_on, goes_on));
    }
}

/// A point is held to its field's limits, and lands on a vertex as any dot
/// does.
#[test]
fn a_point_has_its_fields_limits_and_lands() {
    let proj = views()[0];
    let mut w = one_path();
    w.scene.entities[0].blocks_mut().next().unwrap().fields[1].value =
        PropValue::Vec3([-8.0, 0.0, 0.0]);
    w.resolve();
    let from = paths(&w)[0].0.at(1);
    let [p, q] = [from, from + Vec3::new(9.0, 0.0, 0.0)].map(|v| proj.project(v).unwrap());
    drop(hold(&mut w, &proj, &Held::default(), [p, q], Keys::None));
    let now = stops(w.scene.entities[0].blocks().next().unwrap());
    assert_eq!(now[1][0], 8.0, "{now:?}");

    let mut e = one_path().scene.entities.remove(0);
    e.collider = None;
    let mut w = world(vec![e, drawn("model", "box", [3.0, 0.0, 1.0])]);
    let corner = w.resolved.items[1]
        .matrix
        .transform_point(Vec3::new(0.5, 0.5, -0.5));
    let at = paths(&w)[0].0.at(2);
    let [p, q] = [at, corner].map(|v| proj.project(v).unwrap());
    let vertex = Held {
        vertex: true,
        ..Held::default()
    };
    drop(hold(&mut w, &proj, &vertex, [p, q], Keys::None));
    let is = paths(&w)[0].0.at(2);
    assert!(near(is, corner, 1e-4), "{is:?} {corner:?}");
}

/// In a view along an axis a point goes square to it: its number along the
/// axis keeps its bits, moved or put in on a segment that is square to it.
#[test]
fn a_point_keeps_its_depth_in_an_axis_view() {
    let odd = 0.123_456_7;
    for (axis, proj) in axis_views(Vec3::new(1.0, 0.0, 1.0), 12.0) {
        let mut e = Entity::new("e");
        let mut p = patrol(0.0, false);
        // (A row across the view, all of it as deep.)
        let mut row = [[0.0; 3], [1.0; 3], [2.0; 3]];
        for at in &mut row {
            at[axis] = odd;
        }
        p.fields[0].value = PropValue::Vec3s(row.to_vec());
        e.set_blocks(vec![p]);
        let fresh = world(vec![e]);
        let path = &paths(&fresh)[0].0;
        for (at, keys, i, n) in [
            (path.at(1), Keys::None, 1, 3),
            (path.path().point(0, 0.5).unwrap(), Keys::Shift, 1, 4),
        ] {
            let mut w = world(fresh.scene.entities.clone());
            let p = proj.project(at).unwrap();
            let to = p + Vec2::new(37.0, 21.0);
            drop(hold(&mut w, &proj, &Held::default(), [p, to], keys));
            let now = stops(w.scene.entities[0].blocks().next().unwrap());
            assert_eq!(now.len(), n);
            assert_eq!(now[i][axis].to_bits(), odd.to_bits(), "{axis}: {now:?}");
            let is = proj.project(paths(&w)[0].0.at(i)).unwrap();
            assert!((is - to).length() < 0.5, "{axis}: {is:?} {to:?}");
        }
    }
}

/// An entity as they mostly are: its collider has no offset, and its path
/// begins where it is, as a `Point` of its does. `aside` is how far along X
/// the collider is after all.
fn ordinary(aside: f32) -> World {
    let mut e = Entity::new("e");
    e.collider = collides(ShapeDef::Sphere { radius: 0.5 }, [aside, 0.0, 0.0]);
    let post = block("guard", &[("post", PropValue::Vec3([0.0; 3]))]);
    e.set_blocks(vec![post, patrol(0.0, false)]);
    world(vec![e])
}

/// Where a path's point and centers are at one place the point is meant, by a
/// drag, by Ctrl + click and by Delete, which is never the entity's there. The
/// center has its dot again when the point is elsewhere.
#[test]
fn a_paths_point_comes_before_the_centers_there() {
    let held = Held::default();
    let now = |w: &World| stops(w.scene.entities[0].blocks().nth(1).unwrap());
    let moved = |w: &World, mut want: Entity| {
        want.blocks_mut().nth(1).unwrap().fields[0].value = PropValue::Vec3s(now(w));
        assert_eq!(w.scene.entities[0], want, "its points and nothing else");
    };
    let delete = |at: Pos2| Mouse {
        over: Some(at),
        at: Some(at),
        delete: true,
        ..Mouse::default()
    };
    let first = ordinary(0.0).scene.entities.remove(0);
    for proj in views() {
        let p = proj.project(Vec3::ZERO).unwrap();
        // (Two ways, along no axis: a radius would go along its own.)
        for way in [Vec2::new(31.0, 23.0), Vec2::new(-17.0, 35.0)] {
            let mut w = ordinary(0.0);
            drop(hold(&mut w, &proj, &held, [p, p + way], Keys::None));
            assert_eq!(now(&w)[1..], RIGHT_ANGLE[1..]);
            let is = proj.project(paths(&w)[0].0.at(0)).unwrap();
            assert!((is - p - way).length() < 0.5, "{is:?}");
            moved(&w, first.clone());
            // The button held a while before the mouse goes.
            let mut w = ordinary(0.0);
            let mut tools = Tools::default();
            for (at, starts) in [(p, true), (p + way, false)] {
                let mouse = holding(p, at, starts);
                frame(&mut w, &mut tools, SEL, &proj, mouse, &held);
            }
            assert!(now(&w)[0] != RIGHT_ANGLE[0]);
            moved(&w, first.clone());
            // The collider's center has its dot again.
            w.scene.entities[0]
                .blocks_mut()
                .next()
                .unwrap()
                .fields
                .clear();
            w.resolve();
            let was = now(&w);
            drop(hold(&mut w, &proj, &held, [p, p + way], Keys::None));
            assert_eq!(now(&w), was);
            let offset = w.scene.entities[0].collider.as_ref().unwrap().offset;
            assert!(offset != [0.0; 3]);
        }
        let mut w = ordinary(0.0);
        let (shown, edit) = click(&mut w, &proj, &held, p, Keys::Ctrl);
        assert!(shown.goes && edit.is_some());
        assert_eq!(now(&w), RIGHT_ANGLE[1..]);
        moved(&w, first.clone());
        let mut w = ordinary(0.0);
        let (shown, edit) =
            Tools::default().shape(&proj, &input(&w, SEL), ABOUT, &delete(p), &held);
        assert!(shown.deleted());
        edit.unwrap().apply(&mut w.scene);
        assert_eq!(now(&w), RIGHT_ANGLE[1..]);
        moved(&w, first.clone());
    }

    // Some pixels beside it a press takes the nearest, and Ctrl + click and
    // Delete the point that the mouse is on all the same.
    let proj = views()[0];
    let p = proj.project(Vec3::ZERO).unwrap();
    let aside = proj.world_per_px(Vec3::ZERO, 5.0);
    let ball = proj.project(Vec3::new(aside, 0.0, 0.0)).unwrap();
    assert!((3.0..7.0).contains(&(ball - p).length()), "{ball:?} {p:?}");
    let q = ball + Vec2::new(31.0, 23.0);
    let mut w = ordinary(aside);
    let first = w.scene.entities[0].clone();
    let mut tools = hold(&mut w, &proj, &held, [ball, q], Keys::None);
    assert_eq!(now(&w), RIGHT_ANGLE);
    assert!(w.scene.entities[0].collider != first.collider);
    // (Also with the collider held, taken back over it.)
    let mouse = Mouse {
        delete: true,
        ..holding(ball, p, false)
    };
    let (shown, edit) = tools.shape(&proj, &input(&w, SEL), ABOUT, &mouse, &held);
    assert!(shown.deleted() && !tools.dragging());
    edit.unwrap().apply(&mut w.scene);
    assert_eq!(now(&w), RIGHT_ANGLE[1..]);
    let mut w = ordinary(aside);
    click(&mut w, &proj, &held, ball, Keys::Ctrl).1.unwrap();
    assert_eq!(now(&w), RIGHT_ANGLE[1..]);
    moved(&w, first.clone());
    let mut w = ordinary(aside);
    let edit = frame(
        &mut w,
        &mut Tools::default(),
        SEL,
        &proj,
        delete(ball),
        &held,
    );
    assert!(edit.is_some() && now(&w) == RIGHT_ANGLE[1..]);
    moved(&w, first);

    // Two paths that begin at one place: the first block's.
    let mut e = Entity::new("e");
    e.set_blocks(vec![patrol(0.0, false), patrol(0.0, true)]);
    let mut w = world(vec![e]);
    click(&mut w, &proj, &held, p, Keys::Ctrl).1.unwrap();
    let left: Vec<_> = w.scene.entities[0]
        .blocks()
        .map(|b| stops(b).len())
        .collect();
    assert_eq!(left, [2, 3]);
}

/// Of two lines that are both under the mouse the nearest takes the new point.
#[test]
fn the_nearest_line_takes_the_new_point() {
    let proj = views()[0];
    let middle = Vec3::new(2.0, 0.0, 1.0);
    let beside = proj.world_per_px(middle, 6.0);
    let mut e = Entity::new("e");
    e.set_blocks(vec![patrol(0.0, false), patrol(beside, false)]);
    let [a, b] = [0.0, beside].map(|x| proj.project(middle + Vec3::new(x, 0.0, 0.0)).unwrap());
    for (at, want) in [(a + (b - a) * 0.2, [4, 3]), (a + (b - a) * 0.8, [3, 4])] {
        let mut w = world(vec![e.clone()]);
        let near = paths(&w)
            .iter()
            .filter(|p| p.0.under(&proj, at).is_some())
            .count();
        assert_eq!(near, 2, "both are");
        click(&mut w, &proj, &Held::default(), at, Keys::Shift)
            .1
            .unwrap();
        let now: Vec<_> = w.scene.entities[0]
            .blocks()
            .map(|b| stops(b).len())
            .collect();
        assert_eq!(now, want);
    }
}

/// Ctrl + click is for the path's point the mouse is on. A drag with Ctrl is a
/// drag, of the dot it begins on: the magnet is the other way round, no more.
#[test]
fn a_drag_with_ctrl_takes_the_dot_it_begins_on() {
    let proj = views()[0];
    let held = Held::default();
    let by = proj.world_per_px(Vec3::ZERO, 5.0);
    let up = proj.project(Vec3::new(0.0, 1.0, 0.0)).unwrap();
    // The collider's center some pixels from a point of the path, and a radius
    // of zero at the same place as one, dragged its own way.
    for (radius, x, to) in [(2.0, -by, Pos2::new(90.0, 70.0)), (0.0, 0.0, up)] {
        let new = || {
            let mut e = Entity::new("e");
            e.collider = collides(ShapeDef::Sphere { radius }, [x, 0.0, 0.0]);
            e.set_blocks(vec![patrol(0.0, false)]);
            world(vec![e])
        };
        let from = proj.project(Vec3::new(x, 0.0, 0.0)).unwrap();
        let mut ends = Vec::new();
        for keys in [Keys::None, Keys::Ctrl] {
            let mut w = new();
            drop(hold(&mut w, &proj, &held, [from, to], keys));
            ends.push(w);
            // And with the button held a while before the mouse goes.
            let (mut w, mut tools) = (new(), Tools::default());
            for (at, starts) in [(from + Vec2::new(0.5, 0.0), true), (to, false)] {
                let mouse = with_keys(holding(from, at, starts), keys);
                frame(&mut w, &mut tools, SEL, &proj, mouse, &held);
            }
            ends.push(w);
        }
        for (i, w) in ends.iter().enumerate() {
            let e = &w.scene.entities[0];
            assert_eq!(stops(e.blocks().next().unwrap()), RIGHT_ANGLE, "{i}");
            assert!(e.collider != new().scene.entities[0].collider, "{i}");
            // (The same way in, with Ctrl and without.)
            assert!(e.collider == ends[i % 2].scene.entities[0].collider, "{i}");
        }
    }
}

/// Delete is for the path's point the mouse is on, wherever the button went
/// down and whatever it holds; with a point held, for that one.
#[test]
fn delete_is_for_the_point_that_the_mouse_is_on() {
    let proj = views()[0];
    let held = Held::default();
    let mut w = one_path();
    let ball = proj.project(Vec3::new(-3.0, 0.0, 0.0)).unwrap();
    let [a, c] = [0, 2].map(|i| proj.project(paths(&w)[0].0.at(i)).unwrap());
    assert!((ball - a).length() > 30.0);
    let delete = |from: Pos2, at: Pos2| Mouse {
        delete: true,
        ..holding(from, at, false)
    };
    // The collider's center, dragged onto a point from afar.
    let mut tools = hold(&mut w, &proj, &held, [ball, a], Keys::None);
    assert!(tools.dragging());
    let (shown, edit) = tools.shape(&proj, &input(&w, SEL), ABOUT, &delete(ball, a), &held);
    assert!(shown.deleted() && !tools.dragging());
    edit.unwrap().apply(&mut w.scene);
    let left = |w: &World| stops(w.scene.entities[0].blocks().next().unwrap());
    assert_eq!(left(&w), RIGHT_ANGLE[1..]);

    // The last point, dragged onto the first.
    let mut w = one_path();
    let mut tools = hold(&mut w, &proj, &held, [c, a], Keys::None);
    frame(&mut w, &mut tools, SEL, &proj, delete(c, a), &held).unwrap();
    assert_eq!(left(&w), RIGHT_ANGLE[..2]);
}

/// Of two points some pixels apart, Ctrl + click takes the nearest one out, not
/// the first.
#[test]
fn the_nearest_point_is_the_one_taken_out() {
    let proj = views()[0];
    let near = proj.world_per_px(Vec3::ZERO, 5.0);
    let mut w = one_path();
    let b = w.scene.entities[0].blocks_mut().next().unwrap();
    b.fields[0].value = PropValue::Vec3s(vec![[0.0; 3], [near, 0.0, 0.0], [3.0, 0.0, 0.0]]);
    w.resolve();
    let at = proj.project(Vec3::new(near, 0.0, 0.0)).unwrap();
    let (shown, edit) = click(&mut w, &proj, &Held::default(), at, Keys::Ctrl);
    assert!(edit.is_some() && !shown.deleted(), "only at the click");
    let now = stops(w.scene.entities[0].blocks().next().unwrap());
    assert_eq!(now, [[0.0; 3], [3.0, 0.0, 0.0]]);
}
