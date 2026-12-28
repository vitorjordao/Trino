//! `assets/props.schema.ron` (issue #175, ADR 0092): what it accepts, what it
//! refuses in a scene, and that a project without it is as before.

use trino_scene::schema::{GizmoShape, GizmoSwitch, PROPS_SCHEMA_FILE, PropGizmo, PropsSchema};
use trino_scene::{Library, Prefab, PropField, PropValue, Scene, bake, resolve};

const SCHEMA: &str = r#"(version: 1, kinds: [
    // Comments are fine.
    (kind: "patrol", help: "Walks to and fro.", fields: [
        (key: "speed", default: F32(1.1), min: 0.1, max: 6.0, unit: "m/s"),
        (key: "sight", default: F32(4.0), min: 0.5, max: 8.0, unit: "m", gizmo: Sphere),
        (key: "lives", default: I32(3), min: 1),
        (key: "area", default: Vec3((2.0, 1.0, 2.0)), min: 0.0, gizmo: Box),
        (key: "path", default: Vec3s([]), max: 50.0, gizmo: Path),
        (key: "eye", default: Vec3((0.0, 1.0, 0.0)), gizmo: Point),
        (key: "name", default: Text("")),
        (key: "loot", default: Asset("")),
    ]),
    (kind: "flag"),
])"#;

fn schema() -> PropsSchema {
    PropsSchema::from_ron(SCHEMA).unwrap()
}

fn scene(fields: &str) -> Scene {
    Scene::from_ron(&format!(
        r#"(version: 11, name: "s", entities: [(name: "yard", children: [
            (name: "guard", props: Some((kind: "patrol", fields: [{fields}]))),
        ])])"#
    ))
    .unwrap()
}

fn errors(schema: Option<PropsSchema>, s: &Scene) -> Vec<String> {
    let lib = Library {
        props_schema: schema,
        ..Library::default()
    };
    resolve(s, &lib, 0.0).props_errors
}

#[test]
fn the_schema_reads_and_writes_back() {
    let s = schema();
    assert_eq!(PropsSchema::from_ron(&s.to_ron()).unwrap(), s);
    let p = s.kind("patrol").unwrap().new_props();
    assert_eq!(p.get("sight"), Some(&PropValue::F32(4.0)));
    assert_eq!(p.fields.len(), 8);
    assert!(s.check(&p).is_empty(), "the defaults pass");
}

#[test]
fn a_mistake_in_a_scene_names_the_entity_and_the_range() {
    for (fields, want) in [
        (
            r#"(key: "sight", value: F32(12.0))"#,
            "yard/guard: props `sight` is 12 m, out of the schema's range (0.5 to 8 m)",
        ),
        (
            r#"(key: "lives", value: I32(0))"#,
            "yard/guard: props `lives` is 0, out of the schema's range (at least 1)",
        ),
        (
            r#"(key: "area", value: Vec3((1.0, -1.0, 1.0)))"#,
            "yard/guard: props `area` is -1, out of the schema's range (at least 0)",
        ),
        (
            r#"(key: "path", value: Vec3s([(0.0, 0.0, 0.0), (0.0, 0.0, 51.0)]))"#,
            "yard/guard: props `path` is 51, out of the schema's range (at most 50)",
        ),
        (
            r#"(key: "speeed", value: F32(1.0))"#,
            "yard/guard: props `speeed` is not a field of kind `patrol` in assets/props.schema.ron",
        ),
        (
            r#"(key: "speed", value: I32(1))"#,
            "yard/guard: props `speed` is i32, but the schema has it as f32 in kind `patrol`",
        ),
    ] {
        let s = scene(fields);
        assert_eq!(errors(Some(schema()), &s), [want]);
        assert!(errors(None, &s).is_empty(), "no schema, no rule");
    }
    let mut s = scene("");
    s.entities[0].children[0].props.as_mut().unwrap().kind = "patroll".into();
    assert_eq!(
        errors(Some(schema()), &s),
        ["yard/guard: props kind `patroll` is not in assets/props.schema.ron"]
    );
}

/// The limits themselves pass: 0.1 in a scene is an `f32`, and as an `f64` it
/// is not the schema's 0.1.
#[test]
fn a_value_at_the_limit_passes() {
    for v in ["0.1", "6.0"] {
        let s = scene(&format!(r#"(key: "speed", value: F32({v}))"#));
        assert!(errors(Some(schema()), &s).is_empty(), "{v}");
    }
    // 0.7 as an f32 is under 0.7 as an f64, and 1.1 is over: both are the limit.
    let both = SCHEMA.replace("min: 0.1, max: 6.0", "min: 0.7, max: 1.1");
    let both = PropsSchema::from_ron(&both).unwrap();
    for v in ["0.7", "1.1"] {
        let s = scene(&format!(r#"(key: "speed", value: F32({v}))"#));
        assert_eq!(errors(Some(both.clone()), &s), [""; 0], "{v}");
    }
}

/// A key left out is no mistake, and the default stays out of the bake.
#[test]
fn a_schema_changes_no_baked_byte() {
    let s = scene(r#"(key: "sight", value: F32(2.0))"#);
    let with = Library {
        props_schema: Some(schema()),
        ..Library::default()
    };
    let (a, b) = (
        bake::to_tscn(&s, &with),
        bake::to_tscn(&s, &Library::default()),
    );
    assert_eq!(a, b);
    assert!(a.1.is_empty(), "{:?}", a.1);
}

/// A gizmo's options are read, written back, and left out when they say
/// nothing: a file from before them is written as it was.
#[test]
fn a_gizmo_has_options() {
    let with = |gizmo: &str| {
        format!(
            r#"(version: 1, kinds: [(kind: "zone", fields: [
            (key: "size", default: Vec3((2.0, 2.0, 2.0)), gizmo: {gizmo}),
            (key: "center", default: Vec3((0.0, 1.0, 0.0))),
        ])])"#
        )
    };
    let gizmo = |s: &PropsSchema| s.kinds[0].fields[0].gizmo.clone().unwrap();
    let all = r#"Box(offset: "center", scaled: true, color: (255, 120, 60), arrow: true, label: "Pushes (out)")"#;
    let s = PropsSchema::from_ron(&with(all)).unwrap();
    assert_eq!(
        gizmo(&s),
        PropGizmo {
            shape: GizmoShape::Box,
            offset: Some("center".into()),
            scaled: true,
            color: Some([255, 120, 60]),
            arrow: true,
            label: "Pushes (out)".into(),
            ..GizmoShape::Box.into()
        }
    );
    let text = s.to_ron();
    assert_eq!(PropsSchema::from_ron(&text).unwrap(), s, "{text}");
    // Some of them, over lines and with a comment.
    let some = "Box( // who\n label: \"A\",\n )";
    let s = PropsSchema::from_ron(&with(some)).unwrap();
    assert_eq!((gizmo(&s).label.as_str(), gizmo(&s).scaled), ("A", false));
    assert_eq!(PropsSchema::from_ron(&s.to_ron()).unwrap(), s);
    // None of them, both ways to write it.
    for none in ["Box", "Box()"] {
        let s = PropsSchema::from_ron(&with(none)).unwrap();
        assert_eq!(gizmo(&s), GizmoShape::Box.into());
        assert!(s.to_ron().contains("gizmo: Box,"), "{}", s.to_ron());
    }
}

/// A path is closed or smooth for every entity, or where a `Bool` field of
/// its block says so (issue #338).
#[test]
fn a_path_is_closed_and_smooth_for_all_or_by_a_field() {
    let with = |gizmo: &str| {
        let text = format!(
            r#"(version: 1, kinds: [(kind: "rail", fields: [
            (key: "stops", default: Vec3s([]), gizmo: {gizmo}),
            (key: "loop", default: Bool(true)),
            (key: "marks", default: Bools([])),
        ])])"#
        );
        PropsSchema::from_ron(&text)
    };
    let gizmo = |s: &PropsSchema| s.kinds[0].fields[0].gizmo.clone().unwrap();
    let s = with(r#"Path(closed: "loop", smooth: true, arrow: true)"#).unwrap();
    let g = gizmo(&s);
    assert_eq!(g.closed, GizmoSwitch::Field("loop".into()));
    assert_eq!(g.smooth, GizmoSwitch::Always(true));
    assert!(g.arrow);
    let text = s.to_ron();
    assert!(text.contains(r#"closed: "loop""#), "{text}");
    assert_eq!(PropsSchema::from_ron(&text).unwrap(), s, "{text}");
    // What it is for an entity: a block without the field says no, whatever
    // the schema's default is, since the game reads nothing there.
    let says = |v| [PropField::new("loop", v)];
    assert!(g.closed.of(&says(PropValue::Bool(true))));
    assert!(!g.closed.of(&says(PropValue::Bool(false))));
    assert!(!g.closed.of(&says(PropValue::I32(1))));
    assert!(!g.closed.of(&[]) && g.smooth.of(&[]));
    let other = PropField::new("armed", PropValue::Bool(true));
    assert!(!g.closed.of(&[other]), "another field's yes");
    // Of a key written twice, the one a game reads.
    let twice = |a, b| [a, b].map(|on| PropField::new("loop", PropValue::Bool(on)));
    assert!(g.closed.of(&twice(true, false)) && !g.closed.of(&twice(false, true)));
    // No is what a path without options is, and is written as.
    for none in ["Path", "Path()", "Path(closed: false, smooth: false)"] {
        let s = with(none).unwrap();
        assert_eq!(gizmo(&s), GizmoShape::Path.into());
        assert!(s.to_ron().contains("gizmo: Path,"), "{}", s.to_ron());
    }
    for (wrong, want) in [
        (
            r#"Path(closed: "lop")"#,
            "closed is `lop`, which is not a field",
        ),
        (
            r#"Path(smooth: "stops")"#,
            "smooth is `stops`, which is not",
        ),
        (
            r#"Path(closed: "marks")"#,
            "closed is `marks`, which is not",
        ),
        ("Path(closed: 1)", "expected true, false or the key"),
    ] {
        let e = with(wrong).unwrap_err();
        assert!(e.contains(want), "{wrong}: {e}");
    }
    for option in ["closed: true", "smooth: false", r#"closed: "on""#] {
        let e = PropsSchema::from_ron(&format!(
            r#"(version: 1, kinds: [(kind: "k", fields: [
                (key: "r", default: F32(1.0), gizmo: Sphere({option})),
                (key: "on", default: Bool(true)),
            ])])"#
        ));
        let e = e.unwrap_err();
        assert!(e.contains("are a Path's, not a Sphere's"), "{option}: {e}");
    }
}

/// What an instance puts in a prefab's part is held to the schema too.
#[test]
fn an_instances_value_is_checked() {
    let mut lib = Library {
        props_schema: Some(schema()),
        ..Library::default()
    };
    let prefab = r#"(version: 9, root: (name: "p", props: Some((kind: "patrol", fields: [(key: "sight", value: F32(4.0))]))))"#;
    lib.prefabs
        .insert("prefabs/p".into(), Prefab::from_ron(prefab).unwrap());
    let s = Scene::from_ron(
        r#"(version: 11, name: "s", entities: [(name: "i", prefab: Some((path: "prefabs/p",
            overrides: [(target: "", props: [(key: "sight", value: F32(9.0))])])))])"#,
    )
    .unwrap();
    assert_eq!(
        resolve(&s, &lib, 0.0).props_errors,
        ["i/p: props `sight` is 9 m, out of the schema's range (0.5 to 8 m)"]
    );
}

#[test]
fn a_schema_with_a_mistake_is_refused() {
    let one = |f: &str| format!(r#"(version: 1, kinds: [(kind: "k", fields: [{f}])])"#);
    for (text, want) in [
        (
            one(r#"(key: "a", default: F32(9.0), max: 8.0)"#),
            "its default is 9, out of",
        ),
        (
            one(r#"(key: "a", default: F32(1.0), min: 2.0, max: 1.0)"#),
            "min and max are not a range",
        ),
        (
            one(r#"(key: "a", default: Bool(true), min: 0.0)"#),
            "which has no range",
        ),
        (
            one(r#"(key: "a", default: I32(1), gizmo: Sphere)"#),
            "a Sphere gizmo shows f32",
        ),
        (one(r#"(key: "a", default: F32(1.0), gizmo: Cube)"#), "Cube"),
        (
            one(r#"(key: "a", default: F32(1.0), gizmo: Sphere(colour: (1, 2, 3)))"#),
            "colour",
        ),
        (
            one(r#"(key: "a", default: F32(1.0), gizmo: Sphere(offset: "b"))"#),
            "offset is `b`, which is not another field",
        ),
        (
            one(r#"(key: "a", default: Vec3((0.0, 0.0, 0.0)), gizmo: Point(offset: "a"))"#),
            "offset is `a`, which is not another field",
        ),
        (
            one(
                r#"(key: "a", default: F32(1.0), gizmo: Sphere(offset: "b")), (key: "b", default: F32(1.0))"#,
            ),
            "offset is `b`, which is not another field",
        ),
        (
            one(r#"(key: "a", default: I32(1)), (key: "a", default: I32(1))"#),
            "a",
        ),
        (one(r#"(key: "a", default: I32(1), rnage: 1)"#), "rnage"),
        (
            one(r#"(key: "a", default: I32(1), min: 0.5)"#),
            "`a` is i32: min and max must be whole",
        ),
        (
            r#"(version: 1, kinds: [(kind: "k"), (kind: "k")])"#.into(),
            "declared twice",
        ),
        (r#"(version: 2, kinds: [])"#.into(), "version 2"),
    ] {
        let e = PropsSchema::from_ron(&text).unwrap_err();
        assert!(e.contains(want), "{want}: {e}");
    }
}

#[test]
fn the_library_loads_it_and_reports_a_broken_one() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("assets")).unwrap();
    assert!(Library::load(dir.path()).props_schema.is_none());
    let file = dir.path().join(PROPS_SCHEMA_FILE);
    std::fs::write(&file, SCHEMA).unwrap();
    assert_eq!(Library::load(dir.path()).props_schema, Some(schema()));
    std::fs::write(&file, "(version: 1, kinds: [").unwrap();
    let lib = Library::load(dir.path());
    assert!(lib.props_schema.is_none());
    assert!(lib.errors.iter().any(|e| e.contains("props.schema.ron")));
}

const HAND_WRITTEN: &str = r#"// The yard, by hand.
(
    version: 11, name: "s",
    entities: [
        (name: "guard", tags: ["a"], /* the one at the gate */
         props: Some((kind: "patrol", fields: [
             (key: "speed", value: F32(1.10)), // brisk
             (key: "sight", value: F32(4.0)),
             (key: "name",  value: Text("a \"quoted\" (name")),
         ]))),
        (name: "post"),
    ],
)
"#;

fn lines_changed(a: &str, b: &str) -> Vec<(String, String)> {
    assert_eq!(a.lines().count(), b.lines().count(), "{b}");
    let pairs = a.lines().zip(b.lines()).filter(|(x, y)| x != y);
    pairs.map(|(x, y)| (x.into(), y.into())).collect()
}

/// One field edited is one line of the file, comments and layout kept.
#[test]
fn an_edited_field_rewrites_one_line() {
    let mut s = Scene::from_ron(HAND_WRITTEN).unwrap();
    assert_eq!(s.to_ron_over(HAND_WRITTEN), HAND_WRITTEN);
    let p = s.entities[0].props.as_mut().unwrap();
    p.fields[1].value = PropValue::F32(6.5);
    let out = s.to_ron_over(HAND_WRITTEN);
    let changed = lines_changed(HAND_WRITTEN, &out);
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].1.trim(), r#"(key: "sight", value: F32(6.5)),"#);
    assert_eq!(Scene::from_ron(&out).unwrap(), s);

    // The value after the odd text, and the text itself.
    s.entities[0].props.as_mut().unwrap().fields[2].value = PropValue::Text("b)".into());
    s.entities[1].name = "gate".into();
    let out = s.to_ron_over(HAND_WRITTEN);
    assert_eq!(lines_changed(HAND_WRITTEN, &out).len(), 3);
    assert_eq!(Scene::from_ron(&out).unwrap(), s);
}

/// What the file leaves out, adds or loses has no line of its own: the scene
/// that comes out is still the one asked for, and far lines stay.
#[test]
fn an_edit_with_no_line_of_its_own_still_saves() {
    let mut s = Scene::from_ron(HAND_WRITTEN).unwrap();
    s.entities[1].visible = false;
    s.entities[1].transform.pos = [1.0, 2.0, 3.0];
    let out = s.to_ron_over(HAND_WRITTEN);
    assert_eq!(Scene::from_ron(&out).unwrap(), s);
    assert!(out.contains("// brisk"), "{out}");
    s.entities.remove(0);
    let out = s.to_ron_over(HAND_WRITTEN);
    assert_eq!(Scene::from_ron(&out).unwrap(), s);
    assert!(out.starts_with("// The yard"), "{out}");
}

/// A file that doesn't parse is written whole.
#[test]
fn a_broken_file_is_written_whole() {
    let s = Scene::from_ron(HAND_WRITTEN).unwrap();
    assert_eq!(s.to_ron_over("(version: 11, name: "), s.to_ron());
    assert_eq!(s.to_ron_over(""), s.to_ron());
}
