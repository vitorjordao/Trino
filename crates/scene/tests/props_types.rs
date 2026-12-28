//! Enumerations, flags, structures, references to a block and curves in the
//! props of a scene (issue #326, ADR 0098).

use trino_core::props::NO_NODE;
use trino_core::scene::{BakedScene, TSCN_BLOCKS_VERSION, TSCN_TYPES_VERSION};
use trino_core::{Curve, PropFields};
use trino_scene::props::{MAX_STRUCT_DEPTH, NodeProps, write_section};
use trino_scene::schema::{FieldSchema, KindSchema, PropsSchema};
use trino_scene::{
    BlockOverride, BlockRef, CurveProp, Entity, Library, Override, Prefab, PrefabInstance,
    PropField, PropValue, PropsComponent, Scene, authored, bake, codegen, resolve,
};

const SCHEMA: &str = r#"(
    version: 1,
    kinds: [
        (kind: "guard", fields: [
            (key: "mode", default: Enum("walk"), options: ["idle", "walk", "run"]),
            (key: "moods", default: Enums([]), options: ["calm", "angry"]),
            (key: "hurt_by", default: Flags(["fire"]), options: ["fire", "ice", "wind"]),
            (key: "eye", default: Struct([]), fields: [
                (key: "range", default: F32(4.0), min: 0.0, max: 9.0, unit: "m"),
                (key: "sees", default: Enum("all"), options: ["none", "all"]),
            ]),
            (key: "stops", default: Structs([]), fields: [
                (key: "at", default: Vec3((0.0, 0.0, 0.0))),
                (key: "wait", default: F32(1.0), min: 0.0),
                (key: "then", default: Struct([]), fields: [
                    (key: "who", default: Entity("")),
                    (key: "opens", default: Block((entity: "")), block: "door"),
                    (key: "loot", default: Asset("models/coin")),
                ]),
            ]),
            (key: "opens", default: Block((entity: "")), block: "door"),
            (key: "shuts", default: Blocks([]), block: "door"),
            (key: "fade", default: Curve((keys: [(time: 0.0, value: 1.0), (time: 1.0, value: 0.0)]))),
        ]),
        (kind: "door", fields: [(key: "n", default: I32(0))]),
    ],
)"#;

/// A guard with one of each, and a gate with two doors.
const SCENE: &str = r#"(
    version: 14,
    name: "types",
    entities: [
        (name: "ground"),
        (name: "guard", props: Some((kind: "guard", fields: [
            (key: "mode", value: Enum("run")), // fast
            (key: "moods", value: Enums(["angry", "calm"])),
            (key: "hurt_by", value: Flags(["fire", "wind"])),
            (key: "eye", value: Struct([
                (key: "range", value: F32(2.5)),
                (key: "sees", value: Enum("none")),
            ])),
            (key: "stops", value: Structs([
                [
                    (key: "at", value: Vec3((1.0, 2.0, 3.0))),
                    (key: "wait", value: F32(0.5)), // a while
                    (key: "then", value: Struct([
                        (key: "who", value: Entity("ground")),
                        (key: "opens", value: Block((entity: "gate", nth: 1))),
                        (key: "loot", value: Asset("models/coin")),
                    ])),
                ],
                [],
                [(key: "wait", value: F32(3.0))],
            ])),
            (key: "opens", value: Block((entity: "gate"))),
            (key: "shuts", value: Blocks([(entity: "gate", nth: 1), (entity: "")])),
            (key: "fade", value: Curve((post: Loop, keys: [
                (time: 0.0, value: 1.0, in: Auto, out: Step),
                (time: 0.1, value: 0.5, in: Slope(-0.0), out: Linear),
                (time: 2.0, value: 0.0, in: Flat, out: Auto),
            ]))),
        ]))),
        (name: "gate", blocks: [
            (kind: "door", fields: [(key: "n", value: I32(1))]),
            (kind: "guard"),
            (kind: "door", fields: [(key: "n", value: I32(2))]),
        ]),
    ],
)
"#;

fn library() -> Library {
    Library {
        props_schema: Some(PropsSchema::from_ron(SCHEMA).unwrap()),
        ..Library::default()
    }
}

fn check_guard(guard: &PropFields) {
    assert_eq!(guard.get_enum("mode"), Some(2));
    let moods = guard.get_list("moods").unwrap();
    assert_eq!(
        [0, 1, 2].map(|i| moods.enum_index(i)),
        [Some(1), Some(0), None]
    );
    assert_eq!(guard.get_flags("hurt_by"), Some(0b101));
    let eye = guard.get_struct("eye").unwrap();
    assert_eq!(
        (eye.get_f32("range"), eye.get_enum("sees")),
        (Some(2.5), Some(0))
    );
    let stops = guard.get_list("stops").unwrap();
    assert_eq!(stops.len(), 3);
    let first = stops.fields(0).unwrap();
    assert_eq!(first.get_vec3("at").unwrap().z, 3.0);
    let then = first.get_struct("then").unwrap();
    assert_eq!(then.get_ref("who"), Some(0));
    assert_eq!(then.get_block("opens").unwrap().get_i32("n"), Some(2));
    assert_eq!(
        then.get_asset("loot"),
        Some(trino_core::asset_id("models/coin"))
    );
    assert!(stops.fields(1).unwrap().is_empty());
    assert_eq!(stops.fields(2).unwrap().get_f32("wait"), Some(3.0));
    let door = guard.get_block("opens").unwrap();
    assert_eq!(
        (door.node(), door.kind(), door.get_i32("n")),
        (2, "door", Some(1))
    );
    let shuts = guard.get_list("shuts").unwrap();
    assert_eq!(shuts.block(0).unwrap().get_i32("n"), Some(2));
    assert!(shuts.len() == 2 && shuts.block(1).is_none());
}

#[test]
fn every_type_comes_back_from_ron_the_bake_and_the_exported_code() {
    let (s, lib) = (Scene::from_ron(SCENE).unwrap(), library());
    assert_eq!(s.to_ron_over(SCENE), SCENE, "not a byte of the file");
    let text = s.to_ron();
    assert!(text.contains("version: 14"));
    assert_eq!(Scene::from_ron(&text).unwrap(), s);

    let (blob, warnings) = bake::to_tscn(&s, &lib);
    assert_eq!(warnings, [""; 0]);
    assert_eq!(blob[4..6], TSCN_TYPES_VERSION.to_le_bytes());
    let baked = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
    baked.validate_props().unwrap();
    let guard = baked.props(1).unwrap();
    check_guard(&guard);
    // The curve is the one its keys make.
    let Some(PropValue::Curve(def)) = s.entities[1].props.as_ref().unwrap().get("fade") else {
        panic!()
    };
    let keys = def.keys().unwrap();
    let own = Curve::new(&keys, def.pre.into(), def.post.into());
    let read = guard.get_curve("fade").unwrap();
    for i in -100..300 {
        let t = i as f32 * 0.03;
        assert_eq!(read.evaluate(t).to_bits(), own.evaluate(t).to_bits());
    }

    let (code, warnings) = codegen::to_rust(&s, &lib);
    assert_eq!(warnings, [""; 0]);
    let table = code.split_once("PROPS_BYTES: [u8; ").unwrap().1;
    let table = table.split_once("] = [").unwrap().1;
    let table = table.split_once("];").unwrap().0;
    let hex = table.split(',').map(str::trim).filter(|b| !b.is_empty());
    let bytes: Vec<u8> = hex
        .map(|b| u8::from_str_radix(&b[2..], 16).unwrap())
        .collect();
    assert_eq!(bytes, baked.props_section().bytes());
    assert!(code.contains("eye: {range: 2.5, sees: option 0}"), "{code}");
}

/// A save changes one line for one value, inside a structure of a list too.
#[test]
fn an_edit_deep_in_a_list_is_one_line() {
    let mut s = Scene::from_ron(SCENE).unwrap();
    let p = s.entities[1].props.as_mut().unwrap();
    let stops = p.fields.iter_mut().find(|f| f.key == "stops").unwrap();
    let PropValue::Structs(l) = &mut stops.value else {
        panic!()
    };
    l[0][1].value = PropValue::F32(0.75);
    let saved = s.to_ron_over(SCENE);
    assert_eq!(
        saved,
        SCENE.replace("F32(0.5)), // a while", "F32(0.75)), // a while")
    );
    let PropValue::Structs(l) = &mut s.entities[1].props.as_mut().unwrap().fields[4].value else {
        panic!()
    };
    l.swap(0, 2);
    l.push(vec![PropField::new("wait", PropValue::F32(8.0))]);
    assert_eq!(Scene::from_ron(&s.to_ron_over(SCENE)).unwrap(), s);
}

/// A structure of a list has no name: two edits between two saves can be read
/// in two ways, and then the comments go, and are said, instead of landing
/// beside another one.
#[test]
fn a_comment_never_goes_to_another_structure() {
    let file = r#"(
    version: 14,
    name: "f",
    entities: [
        (name: "a", props: Some((kind: "k", fields: [(key: "stops", value: Structs([
            [(key: "at", value: I32(1)), (key: "wait", value: I32(5))], // gate
            [(key: "at", value: I32(2)), (key: "wait", value: I32(5))], // well
            [(key: "at", value: I32(3)), (key: "wait", value: I32(5))], // barn
        ]))]))),
    ],
)
"#;
    let of = |change: &dyn Fn(&mut Vec<Vec<PropField>>)| {
        let mut s = Scene::from_ron(file).unwrap();
        let fields = &mut s.entities[0].props.as_mut().unwrap().fields;
        let PropValue::Structs(stops) = &mut fields[0].value else {
            panic!()
        };
        change(stops);
        let saved = s.to_ron_over(file);
        assert_eq!(Scene::from_ron(&saved).unwrap(), s, "{saved}");
        (saved.clone(), trino_scene::lost_comments(file, &saved))
    };
    let wait = |s: &mut Vec<PropField>, v| s[1].value = PropValue::I32(v);
    // One changed; or they only changed places; or one went.
    let (saved, lost) = of(&|s| wait(&mut s[1], 7));
    assert_eq!(
        saved,
        file.replacen(
            "I32(2)), (key: \"wait\", value: I32(5))",
            "I32(2)), (key: \"wait\", value: I32(7))",
            1
        )
    );
    assert_eq!(lost, [""; 0]);
    let (saved, lost) = of(&|s| s.swap(0, 2));
    assert!(saved.contains("I32(3)), (key: \"wait\", value: I32(5))], // barn"));
    assert_eq!(lost, [""; 0]);
    // Two changed places and both changed; the first went and the second changed.
    let (_, lost) = of(&|s| {
        s.swap(0, 1);
        wait(&mut s[0], 8);
        wait(&mut s[1], 9);
    });
    assert_eq!(lost, ["// gate", "// well"]);
    let (_, lost) = of(&|s| {
        s.remove(0);
        wait(&mut s[0], 8);
    });
    assert_eq!(lost, ["// gate", "// well"]);
}

/// The same for whatever has a place and no name: a curve's keys, the blocks
/// of a list, points. The only one that changed keeps its comment; two edits
/// between two saves can be read in two ways, and both comments are said.
#[test]
fn a_comment_never_goes_to_another_element() {
    let key = |time: f32, value: f32| trino_scene::curve::KeyDef {
        time,
        value,
        in_tangent: Default::default(),
        out: Default::default(),
    };
    let curve = |keys| {
        PropValue::Curve(CurveProp {
            keys,
            ..Default::default()
        })
    };
    let door = |entity: &str, nth| BlockRef {
        entity: entity.into(),
        nth,
    };
    // As the file has it (`at` is one element), what the one between becomes,
    // and the list without its first, the second changed and one more.
    let cases = [
        (
            "Curve((keys: [",
            [
                "(time: 0.0, value: 1.0)",
                "(time: 1.0, value: 0.5)",
                "(time: 2.0, value: 0.0)",
            ],
            "]))",
            curve(vec![key(0.0, 1.0), key(1.0, 9.0), key(2.0, 0.0)]),
            curve(vec![key(1.0, 9.0), key(2.0, 0.0), key(3.0, 4.0)]),
        ),
        (
            "Blocks([",
            [
                r#"(entity: "a")"#,
                r#"(entity: "b")"#,
                r#"(entity: "c", nth: 1)"#,
            ],
            "])",
            PropValue::Blocks(vec![door("a", 0), door("b", 3), door("c", 1)]),
            PropValue::Blocks(vec![door("b", 3), door("c", 1), door("d", 0)]),
        ),
        (
            "Vec3s([",
            ["(0.0, 0.0, 0.0)", "(1.0, 0.0, 0.0)", "(2.0, 0.0, 0.0)"],
            "])",
            PropValue::Vec3s(vec![[0.0; 3], [9.0; 3], [2.0, 0.0, 0.0]]),
            PropValue::Vec3s(vec![[9.0; 3], [2.0, 0.0, 0.0], [3.0; 3]]),
        ),
    ];
    for (open, [a, b, c], close, one, two) in cases {
        // (A file has the lowest version that holds it.)
        let version = if open == "Vec3s([" { 11 } else { 14 };
        let file = format!(
            "(\n    version: {version},\n    name: \"f\",\n    entities: [\n        \
             (name: \"a\", props: Some((kind: \"k\", fields: [(key: \"l\", value: {open}\n            \
             {a}, // start\n            {b}, // mid\n            {c}, // end\n        \
             {close})]))),\n    ],\n)\n"
        );
        let save = |value: PropValue| {
            let mut s = Scene::from_ron(&file).unwrap_or_else(|e| panic!("{file}: {e}"));
            s.entities[0].props.as_mut().unwrap().fields[0].value = value;
            let saved = s.to_ron_over(&file);
            assert_eq!(Scene::from_ron(&saved).unwrap(), s, "{saved}");
            let lost = trino_scene::lost_comments(&file, &saved);
            (saved, lost)
        };
        let (saved, lost) = save(one);
        assert_eq!(lost, [""; 0], "{saved}");
        for (line, was) in saved.lines().zip(file.lines()) {
            assert!(
                line == was || was.contains("// mid") && line.contains("// mid"),
                "{saved}"
            );
        }
        let (saved, lost) = save(two);
        assert_eq!(lost, ["// start", "// mid"], "{saved}");
        let end = saved.lines().find(|l| l.contains("// end")).unwrap();
        assert!(end.contains(c), "{saved}");
    }
}

/// One that went and another at the end leave the same number of them: the new
/// one is not the old one.
#[test]
fn a_structure_added_at_the_end_is_not_the_one_that_went() {
    let file = r#"(
    version: 14,
    name: "f",
    entities: [
        (name: "a", props: Some((kind: "k", fields: [(key: "stops", value: Structs([
            [(key: "wait", value: I32(1))], // gate
            [(key: "wait", value: I32(2))], // well
        ]))]))),
    ],
)
"#;
    let mut s = Scene::from_ron(file).unwrap();
    let fields = &mut s.entities[0].props.as_mut().unwrap().fields;
    let PropValue::Structs(stops) = &mut fields[0].value else {
        panic!()
    };
    stops.remove(0);
    stops.push(vec![PropField::new("wait", PropValue::I32(3))]);
    let saved = s.to_ron_over(file);
    assert_eq!(Scene::from_ron(&saved).unwrap(), s, "{saved}");
    assert!(saved.contains("I32(2))], // well"), "{saved}");
    assert_eq!(trino_scene::lost_comments(file, &saved), ["// gate"]);
}

/// What `scene check` says of the guard with `field` in place of its own.
fn said(field: &str, lib: &Library) -> Vec<String> {
    let text = format!(
        r#"(version: 14, name: "s", entities: [
            (name: "yard", children: [(name: "guard", props: Some((kind: "guard", fields: [{field}])))]),
            (name: "gate", props: Some((kind: "door"))),
            (name: "bare"),
        ])"#
    );
    let s = Scene::from_ron(&text).unwrap_or_else(|e| panic!("{field}: {e}"));
    let r = resolve(&s, lib, 0.0);
    assert_eq!(r.props_errors, r.warnings);
    // What is wrong still reads, as unset, or does not bake: it never panics.
    if let Ok(bytes) = write_section(&r.props) {
        trino_core::PropsSection::parse(&bytes).unwrap();
    }
    r.warnings
}

#[test]
fn what_is_malformed_is_said_with_the_entity_and_the_key() {
    let lib = library();
    let file = "assets/props.schema.ron";
    let one = "which is not one of the schema's options";
    for (field, want) in [
        (r#"(key: "mode", value: Enum("fly"))"#, format!("`mode` is `fly`, {one} (idle, walk, run)")),
        (r#"(key: "mode", value: I32(1))"#, "`mode` is i32, but the schema has it as enum in kind `guard`".into()),
        (r#"(key: "moods", value: Enums(["calm", "sad"]))"#, format!("`moods` is `sad`, {one} (calm, angry)")),
        (r#"(key: "hurt_by", value: Flags(["ice", "mud"]))"#, format!("`hurt_by` is `mud`, {one} (fire, ice, wind)")),
        (r#"(key: "hurt_by", value: Flags(["ice", "ice"]))"#, "`hurt_by` has the flag `ice` twice".into()),
        (r#"(key: "eye", value: Struct([(key: "range", value: F32(10.0))]))"#, "`eye.range` is 10 m, out of the schema's range (0 to 9 m)".into()),
        (r#"(key: "eye", value: Struct([(key: "rage", value: F32(1.0))]))"#, format!("`eye.rage` is not a field of `eye` in {file}")),
        (r#"(key: "eye", value: Struct([(key: "sees", value: Enum("x"))]))"#, format!("`eye.sees` is `x`, {one} (none, all)")),
        (r#"(key: "stops", value: Structs([[], [(key: "wait", value: Bool(true))]]))"#, "`stops[1].wait` is bool, but the schema has it as f32 in `stops`".into()),
        (r#"(key: "opens", value: Block((entity: "nowhere")))"#, "`opens` refers to `nowhere`, which is not in the scene (a typo, or the entity is hidden or left out on this platform)".into()),
        (r#"(key: "opens", value: Block((entity: "bare")))"#, "`opens` refers to `bare`, which has no block `door`".into()),
        (r#"(key: "opens", value: Block((entity: "gate", nth: 1)))"#, "`opens` refers to `gate`, which has no block `door #2`".into()),
        (r#"(key: "opens", value: Block((entity: "./gate")))"#, "`opens` refers to `./gate` is relative to a prefab, and this entity is not in one".into()),
        (r#"(key: "stops", value: Structs([[(key: "then", value: Struct([(key: "opens", value: Block((entity: "bare")))]))]]))"#, "`stops[0].then.opens` refers to `bare`, which has no block `door`".into()),
        (r#"(key: "fade", value: Curve((keys: [])))"#, "`fade`: a curve needs at least one key".into()),
        (r#"(key: "fade", value: Curve((keys: [(time: 1.0, value: 0.0), (time: 1.0, value: 0.0)])))"#, "`fade`: key 1: time 1 is not after key 0 (1)".into()),
    ] {
        assert_eq!(said(field, &lib), [format!("yard/guard: props {want}")], "{field}");
    }
    let twice = r#"(key: "eye", value: Struct([(key: "range", value: F32(1.0)), (key: "range", value: F32(inf))]))"#;
    let twice = said(twice, &lib).join("\n");
    assert!(
        twice.contains("props `eye` has the key `range` twice"),
        "{twice}"
    );
    assert!(
        twice.contains("props `eye.range` is not a finite number"),
        "{twice}"
    );

    // Without a schema there is nothing to bake a name as.
    let none = Library::default();
    for field in [
        r#"(key: "mode", value: Enum("run"))"#,
        r#"(key: "eye", value: Struct([(key: "mode", value: Flags(["a"]))]))"#,
        r#"(key: "opens", value: Block((entity: "gate")))"#,
    ] {
        let w = said(field, &none);
        assert!(
            w.len() == 1 && w[0].contains("` needs assets/props.schema.ron"),
            "{w:?}"
        );
    }
    assert_eq!(
        said(
            r#"(key: "eye", value: Struct([(key: "a", value: I32(1))]))"#,
            &none
        ),
        [""; 0]
    );

    // Too deep.
    let mut deep = r#"(key: "a", value: I32(1))"#.to_string();
    for _ in 0..MAX_STRUCT_DEPTH {
        deep = format!(r#"(key: "a", value: Struct([{deep}]))"#);
    }
    assert_eq!(said(&deep, &none), [""; 0]);
    let deep = format!(r#"(key: "a", value: Struct([{deep}]))"#);
    let w = said(&deep, &none);
    assert!(
        w.len() == 1 && w[0].contains("over 4 structures one inside another"),
        "{w:?}"
    );
}

/// The schema is held to its own rules, and goes round through its text.
#[test]
fn a_schema_that_makes_no_sense_is_refused() {
    let s = PropsSchema::from_ron(SCHEMA).unwrap();
    assert_eq!(PropsSchema::from_ron(&s.to_ron()).unwrap(), s);
    // New props: a structure has every field, what the default leaves out too.
    let new = s.kind("guard").unwrap().new_props();
    assert_eq!(s.check(&new), [""; 0]);
    let Some(PropValue::Struct(eye)) = new.get("eye") else {
        panic!()
    };
    assert_eq!(eye.len(), 2);
    // (And what the structure's own default says is what a new one has.)
    let own = r#"(version: 1, kinds: [(kind: "k", fields: [
        (key: "eye", default: Struct([(key: "range", value: F32(2.5))]), fields: [
            (key: "range", default: F32(4.0)), (key: "sees", default: I32(7))])])])"#;
    let own = PropsSchema::from_ron(own).unwrap().kinds[0].new_props();
    let want = vec![
        PropField::new("range", PropValue::F32(2.5)),
        PropField::new("sees", PropValue::I32(7)),
    ];
    assert_eq!(own.get("eye"), Some(&PropValue::Struct(want)));
    let long = "k".repeat(300);
    let long =
        format!(r#"(key: "a", default: Structs([]), fields: [(key: "{long}", default: I32(1))])"#);
    let crowd: Vec<String> = (0..257)
        .map(|i| format!(r#"(key: "f{i}", default: I32(1))"#))
        .collect();
    let crowd = format!(
        r#"(key: "a", default: Structs([]), fields: [{}])"#,
        crowd.join(", ")
    );
    // What a new one of a list would have wrong, however deep: the list's own
    // default is empty and hides it.
    for (field, want) in [
        (
            r#"(key: "a", default: Structs([]), fields: [(key: "b", default: Curve((keys: [])))])"#,
            "`a`: props `a.b`: a curve needs at least one key",
        ),
        (
            r#"(key: "a", default: Structs([]), fields: [(key: "b", default: F32(NaN))])"#,
            "`a`: props `a.b` is not a finite number",
        ),
        (
            r#"(key: "s", default: Struct([]), fields: [(key: "a", default: Structs([]), fields: [
                (key: "c", default: Struct([]), fields: [(key: "b", default: F32s([1.0, inf]))])])])"#,
            "`s`: `a`: props `a.c.b` is not a finite number",
        ),
        (
            long.as_str(),
            "`a`: props key `kkkkkkkkkkkkkkkk...` is over",
        ),
        (
            crowd.as_str(),
            "`a`: props `a` has 257 fields, more than the 256",
        ),
    ] {
        let text = format!(r#"(version: 1, kinds: [(kind: "k", fields: [{field}])])"#);
        let e = PropsSchema::from_ron(&text).expect_err(field);
        assert_eq!(e.matches(want).count(), 1, "{want}:\n{e}");
    }
    // An asset with no default is one to pick, there too.
    let pick = r#"(version: 1, kinds: [(kind: "k", fields: [
        (key: "a", default: Structs([]), fields: [(key: "b", default: Asset(""))])])])"#;
    assert!(PropsSchema::from_ron(pick).is_ok());
    for (field, want) in [
        (
            r#"(key: "a", default: Enum("x"))"#,
            "`a` is enum: it needs `options`",
        ),
        (
            r#"(key: "a", default: Enum("x"), options: ["y"])"#,
            "its default: props `a` is `x`",
        ),
        (
            r#"(key: "a", default: Flags([]), options: ["y", "y"])"#,
            "the option `y` is empty or there twice",
        ),
        (
            r#"(key: "a", default: I32(1), options: ["y"])"#,
            "`a` is i32, which has no `options`",
        ),
        (
            r#"(key: "a", default: Struct([]))"#,
            "`a` is structure: it needs `fields`",
        ),
        (
            r#"(key: "a", default: Structs([]), fields: [(key: "b", default: I32(1)), (key: "b", default: I32(1))])"#,
            "the field `b` is empty or there twice",
        ),
        (
            r#"(key: "a", default: Struct([]), fields: [(key: "b", default: F32(9.0), max: 1.0)])"#,
            "`a`: `b`: its default is 9",
        ),
        (
            r#"(key: "a", default: Block((entity: "")))"#,
            "`a` is block: it needs `block`",
        ),
        (
            r#"(key: "a", default: Block((entity: "")), block: "z")"#,
            "`z` is not a kind of this schema",
        ),
        (
            r#"(key: "a", default: Curve((keys: [])))"#,
            "a curve needs at least one key",
        ),
        (
            r#"(key: "a", default: Enum("x"), options: ["x"], max: 1.0)"#,
            "`a` is enum, which has no range",
        ),
    ] {
        let text = format!(r#"(version: 1, kinds: [(kind: "k", fields: [{field}])])"#);
        let e = PropsSchema::from_ron(&text).unwrap_err();
        assert!(e.contains(want), "{want}:\n{e}");
    }
    let many: Vec<String> = (0..33).map(|i| format!("\"{i}\"")).collect();
    let flags = |n: usize| {
        let options = many[..n].join(", ");
        PropsSchema::from_ron(&format!(
            r#"(version: 1, kinds: [(kind: "k", fields: [(key: "a", default: Flags([]), options: [{options}])])])"#
        ))
    };
    assert!(flags(32).is_ok());
    assert!(flags(33).unwrap_err().contains("at most 32"));
}

/// A scene that uses none of these keeps its version and its bytes; one that
/// does keeps the lower rungs' sections.
#[test]
fn the_new_version_is_only_for_the_new_types() {
    let lib = library();
    let mut s = Scene::from_ron(SCENE).unwrap();
    s.entities[1].props.as_mut().unwrap().fields.clear();
    assert!(s.to_ron().contains("version: 13"));
    let (blob, _) = bake::to_tscn(&s, &lib);
    assert_eq!(blob[4..6], TSCN_BLOCKS_VERSION.to_le_bytes());
    s.entities.pop();
    assert!(s.to_ron().contains("version: 11"));
    // The assets a structure names are the scene's.
    let s = Scene::from_ron(SCENE).unwrap();
    assert_eq!(s.asset_refs(), ["models/coin"]);
    // The writer refuses what the validator does.
    let node = |value| NodeProps {
        node: 0,
        kind: "k".into(),
        enabled: true,
        fields: vec![PropField {
            key: "a".into(),
            value,
        }],
    };
    let bad = PropField {
        key: "x".into(),
        value: PropValue::F32(f32::NAN),
    };
    for value in [
        PropValue::Flags(vec![32]),
        PropValue::Curve(Default::default()),
        PropValue::Struct(vec![bad.clone()]),
        PropValue::Structs(vec![vec![], vec![bad]]),
    ] {
        assert!(write_section(&[node(value)]).is_err());
    }
    let unset = PropValue::Block(BlockRef {
        entity: NO_NODE,
        nth: 0,
    });
    assert!(write_section(&[node(unset)]).is_ok());
}

/// A type of issue #326 asks for the new version wherever it is written: a
/// scene's own entity, what an instance changes, a prefab.
#[test]
fn a_new_type_in_an_override_or_a_prefab_asks_for_its_version() {
    let mode = || PropField::new("mode", PropValue::Enum("run".into()));
    let speed = || PropField::new("speed", PropValue::F32(1.0));
    let version = |o: Override| {
        let mut e = Entity::new("post");
        let mut inst = PrefabInstance::new("prefabs/post");
        inst.overrides = vec![o];
        e.prefab = Some(inst);
        let mut nest = Entity::new("nest");
        nest.children.push(e.clone());
        let prefab = Prefab::new(nest);
        let mut s = Scene::new("s");
        s.entities.push(e);
        assert_eq!(Scene::from_ron(&s.to_ron()).unwrap(), s);
        assert_eq!(Prefab::from_ron(&prefab.to_ron()).unwrap(), prefab);
        let written = |text: &str| {
            let line = text
                .lines()
                .find_map(|l| l.trim().strip_prefix("version: "));
            line.unwrap().trim_end_matches(',').parse::<u32>().unwrap()
        };
        assert_eq!(written(&s.to_ron()), s.file_version());
        assert_eq!(written(&prefab.to_ron()), prefab.file_version());
        [s.file_version(), prefab.file_version()]
    };
    let props = |f: PropField| Override {
        props: vec![f],
        ..Override::default()
    };
    let block = |f: PropField| Override {
        blocks: vec![BlockOverride {
            kind: "guard".into(),
            nth: 1,
            fields: vec![f],
            ..BlockOverride::default()
        }],
        ..Override::default()
    };
    assert_eq!(version(props(speed())), [11, 9]);
    assert_eq!(version(block(speed())), [13, 11]);
    assert_eq!(version(props(mode())), [14, 12]);
    assert_eq!(version(block(mode())), [14, 12]);
    let own = |f: PropField| {
        let mut e = Entity::new("a");
        e.props = Some(PropsComponent::new("guard"));
        e.props.as_mut().unwrap().fields.push(f);
        Prefab::new(e).file_version()
    };
    assert_eq!((own(speed()), own(mode())), (9, 12));
}

/// A reference relative to the prefab, in every type that has one, goes to the
/// part of its own instance; one that cannot be read says the whole key.
#[test]
fn a_relative_reference_is_the_instances_own() {
    let prefab = r#"(version: 12, root: (name: "house", children: [
        (name: "door", props: Some((kind: "door"))),
        (name: "bell", props: Some((kind: "guard", fields: [
            (key: "opens", value: Block((entity: "./door"))),
            (key: "shuts", value: Blocks([(entity: ""), (entity: "./door")])),
            (key: "stops", value: Structs([[], [(key: "then", value: Struct([
                (key: "who", value: Entity("./door")),
                (key: "opens", value: Block((entity: "./door"))),
            ]))]])),
        ]))),
    ]))"#;
    let mut lib = library();
    lib.prefabs
        .insert("prefabs/house".into(), Prefab::from_ron(prefab).unwrap());
    let mut s = Scene::new("s");
    for name in ["left", "right"] {
        let mut e = Entity::new(name);
        e.prefab = Some(PrefabInstance::new("prefabs/house"));
        s.entities.push(e);
    }
    let (blob, warnings) = bake::to_tscn(&s, &lib);
    assert_eq!(warnings, [""; 0]);
    let baked = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
    // (An instance, its prefab's root, the door and the bell: four nodes.)
    for (bell, door) in [(3, 2), (7, 6)] {
        let p = baked.props(bell).unwrap();
        assert_eq!(p.get_block("opens").unwrap().node(), door);
        let shuts = p.get_list("shuts").unwrap();
        assert!(shuts.block(0).is_none(), "unset stays so");
        assert_eq!(shuts.block(1).unwrap().node(), door);
        let stop = p.get_list("stops").unwrap().fields(1).unwrap();
        let then = stop.get_struct("then").unwrap();
        assert_eq!(then.get_ref("who"), Some(door));
        assert_eq!(then.get_block("opens").unwrap().node(), door);
    }
    // Out of a prefab.
    let field = r#"(key: "stops", value: Structs([[], [(key: "then", value: Struct([(key: "who", value: Entity("./x"))]))]]))"#;
    assert_eq!(
        said(field, &lib),
        [
            "yard/guard: props `stops[1].then.who` refers to `./x` is relative to a prefab, and \
          this entity is not in one"
        ]
    );
}

/// A project's own bake has everything without `resolve`: the names as they
/// are, the schema to read them with, and where a reference goes.
#[test]
fn the_authored_scene_has_the_types_as_written() {
    let lib = library();
    let mut s = Scene::from_ron(SCENE).unwrap();
    s.entities[1].visible = false;
    let all = authored(&s, &lib);
    let guard = all.entities.iter().position(|e| e.name == "guard").unwrap();
    let block = all.entities[guard].entity.blocks().next().unwrap();
    let kind = lib
        .props_schema
        .as_ref()
        .unwrap()
        .kind(&block.kind)
        .unwrap();
    let Some(PropValue::Block(to)) = block.get("opens") else {
        panic!()
    };
    let door = &kind.field("opens").unwrap().block;
    let second = BlockRef {
        entity: "gate".into(),
        nth: 1,
    };
    let gate = all.entities.iter().position(|e| e.name == "gate");
    let gate = gate.unwrap();
    // (A block of another kind is between the two.)
    assert_eq!(all.target_block(guard, door, to), Ok(Some((gate, 0))));
    assert_eq!(all.target_block(guard, door, &second), Ok(Some((gate, 2))));
    let unset = BlockRef::default();
    assert_eq!(all.target_block(guard, door, &unset), Ok(None));
    let third = BlockRef { nth: 2, ..second };
    let e = all.target_block(guard, door, &third).unwrap_err();
    assert_eq!(e, "`gate`, which has no block `door #3`");
    let bare = BlockRef {
        entity: "ground".into(),
        nth: 0,
    };
    assert!(all.target_block(guard, door, &bare).is_err());
}

/// `nth` counts the blocks of the reference's own kind, whatever comes first
/// on the entity: in the bake and for a project's own.
#[test]
fn a_reference_counts_only_the_blocks_of_its_kind() {
    let lib = library();
    let of = |nth: usize| {
        let text = format!(
            r#"(version: 14, name: "n", entities: [
                (name: "guard", props: Some((kind: "guard", fields: [
                    (key: "opens", value: Block((entity: "gate", nth: {nth})))]))),
                (name: "gate", blocks: [
                    (kind: "guard"),
                    (kind: "door", fields: [(key: "n", value: I32(7))]),
                ]),
            ])"#
        );
        let s = Scene::from_ron(&text).unwrap();
        let (blob, warnings) = bake::to_tscn(&s, &lib);
        let baked = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
        let door = baked.props(0).unwrap().get_block("opens");
        let to = BlockRef {
            entity: "gate".into(),
            nth,
        };
        (
            door.map(|d| (d.kind().to_string(), d.get_i32("n"))),
            warnings,
            authored(&s, &lib).target_block(0, "door", &to),
        )
    };
    let (door, warnings, own) = of(0);
    assert_eq!(door, Some(("door".to_string(), Some(7))));
    assert_eq!(warnings, [""; 0]);
    assert_eq!(own, Ok(Some((1, 1))));
    let (door, warnings, own) = of(1);
    assert_eq!(door, None);
    assert!(
        warnings.iter().any(|w| w.contains("no block `door #2`")),
        "{warnings:?}"
    );
    assert!(own.is_err());
}

/// A schema a project's tool builds: this text, which every engine that reads
/// version 1 reads (ADR 0098 §4). If the text changes, so does every
/// generated file: that is a decision, not a test to fix.
#[test]
fn a_tool_writes_the_schema_with_a_fixed_text() {
    let wait = FieldSchema {
        min: Some(0.0),
        max: Some(9.5),
        unit: "s".into(),
        help: "How long".into(),
        ..FieldSchema::new("wait", PropValue::F32(1.0))
    };
    let guard = KindSchema {
        help: "Walks".into(),
        ..KindSchema::new(
            "guard",
            vec![
                FieldSchema {
                    options: vec!["idle".into(), "walk".into()],
                    ..FieldSchema::new("mode", PropValue::Enum("walk".into()))
                },
                FieldSchema {
                    fields: vec![wait],
                    ..FieldSchema::new("stops", PropValue::Structs(Vec::new()))
                },
                FieldSchema {
                    block: "door".into(),
                    ..FieldSchema::new("opens", PropValue::Block(BlockRef::default()))
                },
                FieldSchema {
                    gizmo: Some(trino_scene::schema::GizmoShape::Sphere.into()),
                    ..FieldSchema::new("sight", PropValue::F32(4.0))
                },
            ],
        )
    };
    let door = KindSchema::new("door", Vec::new());
    let schema = PropsSchema::new(vec![guard, door]);
    assert_eq!(schema.problems(), [""; 0]);
    let text = schema.to_ron();
    assert_eq!(text, WRITTEN);
    assert_eq!(PropsSchema::from_ron(&text).unwrap(), schema);
}

const WRITTEN: &str = r#"(
    version: 1,
    kinds: [
        (
            kind: "guard",
            help: "Walks",
            fields: [
                (
                    key: "mode",
                    default: Enum("walk"),
                    options: [
                        "idle",
                        "walk",
                    ],
                ),
                (
                    key: "stops",
                    default: Structs([]),
                    fields: [
                        (
                            key: "wait",
                            default: F32(1.0),
                            min: 0.0,
                            max: 9.5,
                            unit: "s",
                            help: "How long",
                        ),
                    ],
                ),
                (
                    key: "opens",
                    default: Block((
                        entity: "",
                    )),
                    block: "door",
                ),
                (
                    key: "sight",
                    default: F32(4.0),
                    gizmo: Sphere,
                ),
            ],
        ),
        (
            kind: "door",
            fields: [],
        ),
    ],
)"#;

/// With no schema, a field inside a structure has one type in the whole
/// scene, and in the project, as one outside has.
#[test]
fn a_field_of_a_structure_has_one_type() {
    let scene = |value: &str| {
        let text = format!(
            r#"(version: 14, name: "s", entities: [
                (name: "a", props: Some((kind: "k", fields: [
                    (key: "l", value: Structs([[(key: "x", value: F32(1.0))], [(key: "x", value: {value})]]))])))])"#
        );
        Scene::from_ron(&text).unwrap()
    };
    let lib = Library::default();
    let (good, bad) = (scene("F32(2.0)"), scene("I32(2)"));
    assert_eq!(resolve(&good, &lib, 0.0).warnings, [""; 0]);
    let want = "a: props `l.x` is i32, but `a` has it as f32 in kind `k`";
    assert_eq!(resolve(&bad, &lib, 0.0).warnings, [want]);
    let mut project = trino_scene::props::KindTypes::default();
    let mut said = |file: &str, s: &Scene| -> Vec<String> {
        let r = resolve(s, &lib, 0.0);
        r.items
            .iter()
            .flat_map(|i| project.check(std::path::Path::new(file), i, None))
            .map(|(other, message)| {
                assert_eq!(other, std::path::Path::new("one"));
                message
            })
            .collect()
    };
    assert_eq!(said("one", &good), [""; 0]);
    let said = said("two", &bad);
    assert!(
        said.len() == 1 && said[0].starts_with("a: props `l.x` is i32, but `a` in one has it"),
        "{said:?}"
    );
}

/// The bytes of a v18 scene do not change, and the fuzz corpus starts from
/// them (`TRINO_WRITE_SEED=<dir> cargo test -p trino-scene --test props_types`
/// writes them again): `fuzz/seeds/tscn/types_v18`.
#[test]
fn the_fuzz_seed_is_this_scene() {
    let (blob, _) = bake::to_tscn(&Scene::from_ron(SCENE).unwrap(), &library());
    if let Ok(dir) = std::env::var("TRINO_WRITE_SEED") {
        std::fs::write(std::path::Path::new(&dir).join("types_v18"), blob).unwrap();
        return;
    }
    let seed = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fuzz/seeds/tscn/types_v18"
    );
    assert!(std::fs::read(seed).unwrap() == blob, "write the seed again");
}
