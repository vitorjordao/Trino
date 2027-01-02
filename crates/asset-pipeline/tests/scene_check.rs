//! `scene check` as data (issue #335): each problem knows its file and the
//! entity to select, and the project's tag list is held to.

use std::path::Path;
use std::slice::from_ref;

use trino_asset_pipeline::scene_check::{Checker, Level, Report, scene_files};
use trino_scene::Library;

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn check(root: &Path) -> Report {
    let lib = Library::load(root);
    let mut check = Checker::new(root, &lib);
    for file in scene_files(root) {
        check.scene_file(&file);
    }
    check.report
}

/// (entity, message) of every problem of one file.
fn of<'a>(r: &'a Report, file: &str) -> Vec<(Option<&'a [usize]>, &'a str)> {
    let here = r.problems.iter().filter(|p| {
        let named = p.file.as_ref().and_then(|f| f.file_name());
        named.is_some_and(|n| n == file)
    });
    here.map(|p| (p.entity.as_deref(), p.message.as_str()))
        .collect()
}

const TAGS: &str = r#"(version: 1, tags: [(name: "door", help: "Opens"), (name: "hazard")])"#;

const YARD: &str = r#"(version: 11, name: "yard", entities: [
    (name: "shed", tags: ["door"], children: [
        (name: "spikes", tags: ["hazrad"]),
        (name: "spikes", tags: ["hazard", "Lamp"]),
    ]),
    (name: "off", visible: false, tags: ["dor"]),
])"#;

#[test]
fn a_tag_is_held_to_the_list_only_when_there_is_one() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "scenes/yard.scene.ron", YARD);
    write(
        root,
        "prefabs/trap.prefab.ron",
        r#"(version: 9, root: (name: "trap", children: [(name: "teeth", tags: ["hazards"])]))"#,
    );
    assert_eq!(check(root).problems, [], "without the file a tag is text");

    write(root, "assets/tags.ron", TAGS);
    let r = check(root);
    let list = "is not in assets/tags.ron";
    let want = |at: &[usize], what: &str| (Some(at.to_vec()), what.to_string());
    let got = |file: &str| {
        let all = of(&r, file).into_iter();
        all.map(|(e, m)| (e.map(<[usize]>::to_vec), m.to_string()))
            .collect::<Vec<_>>()
    };
    // Two children of one name, a hidden entity: each message is its own
    // entity's.
    let near = |t: &str, n: &str| format!("tag `{t}` {list} (did you mean `{n}`?)");
    assert_eq!(
        got("yard.scene.ron"),
        [
            want(
                &[0, 0],
                &format!("shed/spikes: {}", near("hazrad", "hazard"))
            ),
            want(&[0, 1], &format!("shed/spikes: tag `Lamp` {list}")),
            want(&[1], &format!("off: {}", near("dor", "door"))),
        ]
    );
    assert_eq!(
        got("trap.prefab.ron"),
        [want(
            &[0, 0],
            &format!("trap/teeth: {}", near("hazards", "hazard"))
        )]
    );
    assert!(r.problems.iter().all(|p| p.level == Level::Error));

    // A list that does not load is one problem, and checks nothing.
    write(root, "assets/tags.ron", "(version: 1, tags: [(");
    let r = check(root);
    assert_eq!(r.problems.len(), 1, "{:?}", r.problems);
    assert!(r.problems[0].message.contains("tags.ron"));
}

#[test]
fn every_problem_leads_to_its_entity() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        "prefabs/lamp.prefab.ron",
        r#"(version: 9, root: (name: "post", children: [
            (name: "bulb", model: Some((path: "models/bulb", material: Some("materials/none"))))]))"#,
    );
    // Siblings of one name: the second is the broken one. A name with `: `
    // in it, a part of an instance, a reference, a variant of one console,
    // a rotation written in two ways.
    write(
        root,
        "scenes/a.scene.ron",
        r#"(version: 12, name: "a", entities: [
            (name: "crate"),
            (name: "crate", model: Some((path: "models/crate", material: Some("materials/gone")))),
            (name: "group: left", children: [
                (name: "ghost", prefab: Some((path: "prefabs/none"))),
            ]),
            (name: "street", children: [(name: "corner"), (name: "lit", prefab: Some((path: "prefabs/lamp")))]),
            (name: "guard", props: Some((kind: "guard", fields: [(key: "post", value: Entity("nobody"))]))),
            (name: "guard", props: Some((kind: "guard", fields: [(key: "post", value: Entity("noone"))]))),
            (name: "sign", model: Some((path: "models/sign")),
                platforms: (n64: Some((material: Some("materials/flat"))))),
            (name: "turned", transform: (pos: (0, 0, 0), rot: (0, 90, 0),
                quat: (0, 0, 0, 1), scale: (1, 1, 1))),
            (name: "off", visible: false, transform: (pos: (0, 0, 0), rot: (0, 0, 0),
                quat: (0, 0, 0, 0), scale: (1, 1, 1))),
        ])"#,
    );
    let r = check(root);
    assert_eq!(r.scenes.len(), 1, "{:?}", r.problems);
    let found = of(&r, "a.scene.ron");
    let at = |part: &str| {
        let mut hits = found.iter().filter(|(_, m)| m.contains(part));
        let hit = hits.next().unwrap_or_else(|| panic!("{part}: {found:#?}"));
        hit.0.unwrap_or_else(|| panic!("{part} has no entity"))
    };
    assert_eq!(at("materials/gone"), [1]);
    assert_eq!(at("prefabs/none"), [2, 0]);
    assert_eq!(at("materials/none"), [3, 1], "a part is its instance's");
    assert_eq!(at("`nobody`"), [4]);
    assert_eq!(at("`noone`"), [5]);
    assert_eq!(at("[n64] sign: unknown material"), [6]);
    assert_eq!(at("turned: "), [7]);
    assert_eq!(at("off: "), [8]);
    assert!(found.iter().all(|(e, _)| e.is_some()), "{found:#?}");
    let live = |part: &str| {
        r.problems
            .iter()
            .any(|p| p.resolved && p.message.contains(part))
    };
    assert!(live("materials/gone") && !live("[n64]") && !live("turned: "));
    let warned: Vec<_> = r.warnings().map(|p| p.entity.clone()).collect();
    assert_eq!(warned, [Some(vec![7])], "said and not refused");

    // One that does not parse is a problem of its file, with no entity.
    write(root, "scenes/b.scene.ron", "(version: 11,");
    let r = check(root);
    let broken = of(&r, "b.scene.ron");
    assert_eq!(broken.len(), 1, "{broken:?}");
    assert_eq!(broken[0].0, None);
    let printed = r.problems.iter().map(|p| p.to_string());
    let named = printed.filter(|p| p.contains("b.scene.ron"));
    assert!(
        named.clone().all(|p| p.matches("b.scene.ron").count() == 1),
        "{:?}",
        named.collect::<Vec<_>>()
    );
    assert_eq!(r.scenes.len(), 1, "only what could be read counts");
}

/// What is wrong may have `: ` and `/` in it like a name: a child is not
/// taken for its parent, and a part is still its instance's.
#[test]
fn a_nested_entity_is_not_taken_for_its_parent() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let turned =
        "transform: (pos: (0, 0, 0), rot: (0, 90, 0), quat: (0, 0, 0, 1), scale: (1, 1, 1))";
    write(
        root,
        "scenes/a.scene.ron",
        &format!(
            r#"(version: 12, name: "a", entities: [
            (name: "yard", children: [
                (name: "plain", {turned}),
                (name: "gate: north", children: [(name: "hinge", {turned})]),
                (name: "lamp", prefab: Some((path: "prefabs/lamp", overrides: [
                    (target: "bulb", hidden: true)]))),
            ]),
        ])"#
        ),
    );
    write(
        root,
        "prefabs/lamp.prefab.ron",
        &format!(
            r#"(version: 10, root: (name: "post", children: [(name: "bulb"), (name: "bulb"), (name: "cap", {turned})]))"#
        ),
    );
    let r = check(root);
    let found = of(&r, "a.scene.ron");
    let at = |start: &str| {
        let mut hits = found.iter().filter(|(_, m)| m.starts_with(start));
        hits.next()
            .unwrap_or_else(|| panic!("{start}: {found:#?}"))
            .0
    };
    assert_eq!(at("yard/plain: "), Some(&[0, 0][..]));
    assert_eq!(at("yard/gate: north/hinge: "), Some(&[0, 1, 0][..]));
    assert_eq!(at("yard/lamp: the override"), Some(&[0, 2][..]));
    let part = of(&r, "lamp.prefab.ron");
    assert_eq!(part.len(), 1, "{part:?}");
    assert_eq!(part[0].0, Some(&[0, 2][..]));
}

/// A kind's key with two types in two scenes is found only by a check of
/// both, and says so. What a prefab's own document shows in the editor is
/// marked like a scene's.
#[test]
fn a_problem_says_who_else_finds_it() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for (file, value) in [("a", "I32(1)"), ("b", "Bool(true)")] {
        let text = format!(
            r#"(version: 11, name: "{file}", entities: [
            (name: "door", props: Some((kind: "door", fields: [(key: "to", value: {value})])))])"#
        );
        write(root, &format!("scenes/{file}.scene.ron"), &text);
    }
    write(
        root,
        "prefabs/lamp.prefab.ron",
        r#"(version: 10, root: (name: "post", transform: (pos: (0, 0, 0), rot: (0, 0, 0),
            quat: (0, 0, 0, 0), scale: (1, 1, 1))))"#,
    );
    let r = check(root);
    let across: Vec<_> = r.problems.iter().filter(|p| p.across.is_some()).collect();
    assert_eq!(across.len(), 1, "{:#?}", r.problems);
    assert_eq!(across[0].across, Some(root.join("scenes/a.scene.ron")));
    assert!(across[0].message.starts_with("door: props `to`"));
    let lib = Library::load(root);
    let mut one = Checker::new(root, &lib);
    one.scene_file(&root.join("scenes/b.scene.ron"));
    assert!(one.report.problems.iter().all(|p| p.across.is_none()));

    let prefab = r.problems.iter().filter(|p| {
        let file = p.file.as_ref().unwrap();
        file.ends_with("lamp.prefab.ron")
    });
    let prefab: Vec<_> = prefab.collect();
    assert!(!prefab.is_empty(), "{:#?}", r.problems);
    assert!(prefab.iter().any(|p| p.resolved), "{prefab:#?}");
}

/// A message about one block of several (`post [door #2]: ..`, ADR 0097)
/// leads to the entity that has it, and so does what an instance changes in a
/// block its prefab has not, hidden or not.
#[test]
fn a_problem_of_a_block_leads_to_its_entity() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "assets/manifest.toml", "version = 1\n");
    write(
        root,
        "prefabs/gate.prefab.ron",
        r#"(version: 11, root: (name: "gate", props: Some((kind: "door"))))"#,
    );
    let gone = r#"prefab: Some((path: "prefabs/gate", overrides: [
        (target: "", blocks: [(kind: "door", nth: 1, enabled: false)])]))"#;
    let scene = |name: &str, lift: &str, more: &str| {
        let text = format!(
            r#"(version: 13, name: "{name}", entities: [(name: "yard", children: [
                (name: "post", blocks: [(kind: "door"), (kind: "door", fields: [
                    (key: "lift", value: {lift}), (key: "cue", value: Asset("sounds/none"))])]),
                {more}])])"#
        );
        write(root, &format!("scenes/{name}.scene.ron"), &text);
    };
    scene("a", "F32(0.5)", "");
    let more = format!(r#"(name: "seen", {gone}), (name: "off", visible: false, {gone})"#);
    scene("b", "I32(1)", &more);
    let r = check(root);
    let b = of(&r, "b.scene.ron");
    let at = |want: &str| {
        let mut of_it = b.iter().filter(|(_, m)| m.contains(want));
        let first = of_it.next().unwrap_or_else(|| panic!("{want}: {b:?}"));
        assert!(of_it.next().is_none(), "{want} said twice: {b:?}");
        first.0
    };
    assert_eq!(at("post [door #2]: props `lift` is i32"), Some(&[0, 0][..]));
    assert_eq!(at("names the asset `sounds/none`"), Some(&[0, 0][..]));
    assert_eq!(at("yard/seen: override of"), Some(&[0, 1][..]));
    assert_eq!(at("yard/off: override of"), Some(&[0, 2][..]));
    // A prefab says it too, whether a scene uses it or not.
    let wrap = format!(r#"(version: 11, root: (name: "wrap", children: [(name: "in", {gone})]))"#);
    write(root, "prefabs/wrap.prefab.ron", &wrap);
    let r = check(root);
    let said = of(&r, "wrap.prefab.ron");
    let want =
        "wrap/in: override of `` changes its block `door #2`, which the prefab does not have";
    assert_eq!(said, [(Some(&[0, 0][..]), want)]);
    let clash = r.problems.iter().find(|p| p.message.contains("is i32"));
    let other = clash.unwrap().across.as_ref().unwrap();
    assert!(other.ends_with("scenes/a.scene.ron"), "{other:?}");
}

/// What is malformed by itself is said of what is hidden as of what is drawn,
/// in the same words and once: in a scene, in a prefab no scene uses, in what
/// an instance changes; with the project's schema and without.
#[test]
fn what_is_hidden_is_said_as_when_it_is_drawn() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "assets/manifest.toml", "version = 1\n");
    let schema = r#"(version: 1, kinds: [(kind: "guard", fields: [
        (key: "mode", default: Enum("walk"), options: ["idle", "walk"]),
        (key: "eye", default: Struct([]), fields: [(key: "range", default: F32(1.0))]),
        (key: "stops", default: Structs([]), fields: [
            (key: "wait", default: F32(1.0)),
            (key: "ease", default: Curve((keys: [(time: 0.0, value: 1.0)]))),
        ]),
        (key: "fade", default: Curve((keys: [(time: 0.0, value: 1.0)]))),
        (key: "opens", default: Block((entity: "")), block: "guard"),
    ])])"#;
    let good = r#"(kind: "guard", fields: [
        (key: "mode", value: Enum("walk")), (key: "eye", value: Struct([])),
        (key: "stops", value: Structs([])), (key: "opens", value: Block((entity: ""))),
        (key: "fade", value: Curve((keys: [(time: 0.0, value: 1.0)])))])"#;
    // (No schema is needed for a structure and a curve.)
    let plain = r#"(kind: "guard", fields: [(key: "eye", value: Struct([])),
        (key: "stops", value: Structs([])), (key: "fade", value: Curve((keys: [(time: 0.0, value: 1.0)])))])"#;
    let needs = "needs assets/props.schema.ron, which says what it can be";
    let mode = format!("`mode` {needs}");
    let opens = format!("`opens` {needs}");
    let both = [
        (
            r#"(key: "fade", value: Curve((keys: [])))"#,
            "`fade`: a curve needs at least one key",
        ),
        (
            r#"(key: "fade", value: Curve((keys: [(time: 1.0, value: 0.0), (time: 0.0, value: 0.0)])))"#,
            "`fade`: key 1: time 0 is not after key 0 (1)",
        ),
        (
            r#"(key: "stops", value: Structs([[(key: "ease", value: Curve((keys: [])))]]))"#,
            "`stops[0].ease`: a curve needs at least one key",
        ),
        (
            r#"(key: "eye", value: Struct([(key: "range", value: F32(1.0)), (key: "range", value: F32(1.0))]))"#,
            "`eye` has the key `range` twice",
        ),
        (
            r#"(key: "eye", value: Struct([(key: "range", value: F32(NaN))]))"#,
            "`eye.range` is not a finite number (NaN or infinity)",
        ),
    ];
    let alone = [
        (r#"(key: "mode", value: Enum("walk"))"#, mode.as_str()),
        (
            r#"(key: "opens", value: Block((entity: "")))"#,
            opens.as_str(),
        ),
    ];
    let run = |own: &str, field: &str, want: &str| {
        let block = format!(r#"(kind: "guard", fields: [{field}])"#);
        let scene = |visible: bool| {
            format!(
                r#"(version: 14, name: "a", entities: [
                    (name: "bare"),
                    (name: "yard", visible: {visible}, children: [
                        (name: "g", props: Some({block})),
                        (name: "many", blocks: [(kind: "door"), {block}]),
                        (name: "p", prefab: Some((path: "prefabs/post", overrides: [
                            (target: "eye", props: [{field}])]))),
                    ]),
                ])"#
            )
        };
        let post = format!(
            r#"(version: 12, root: (name: "post", children: [(name: "eye", props: Some({own}))]))"#
        );
        write(root, "prefabs/post.prefab.ron", &post);
        let unused = format!(
            r#"(version: 12, root: (name: "unused", children: [(name: "in", props: Some({block}))]))"#
        );
        write(root, "prefabs/unused.prefab.ron", &unused);
        let mut both = Vec::new();
        for visible in [true, false] {
            write(root, "scenes/a.scene.ron", &scene(visible));
            let r = check(root);
            let said = |file: &str| -> Vec<(Option<Vec<usize>>, String)> {
                let all = of(&r, file).into_iter();
                // (The schema of this test has no doors.)
                let all = all.filter(|(_, m)| !m.contains("`door`"));
                let mut all: Vec<_> = all
                    .map(|(e, m)| (e.map(<[usize]>::to_vec), m.to_string()))
                    .collect();
                all.sort();
                all
            };
            assert_eq!(
                said("a.scene.ron"),
                [
                    (Some(vec![1, 0]), format!("yard/g: props {want}")),
                    (Some(vec![1, 1]), format!("yard/many [guard]: props {want}")),
                    (Some(vec![1, 2]), format!("yard/p/post/eye: props {want}")),
                ],
                "{want}, visible: {visible}"
            );
            assert_eq!(
                said("unused.prefab.ron"),
                [(Some(vec![0, 0]), format!("unused/in: props {want}"))],
                "{want}"
            );
            assert_eq!(said("post.prefab.ron"), []);
            both.push(r.errors().count());
        }
        assert_eq!(both[0], both[1], "{want}");
    };
    write(root, "assets/props.schema.ron", schema);
    for (field, want) in both {
        run(good, field, want);
    }
    std::fs::remove_file(root.join("assets/props.schema.ron")).unwrap();
    for (field, want) in both {
        run(plain, field, want);
    }
    for (field, want) in alone {
        // (What the prefab has would say it too: it is said of that file.)
        let r = {
            let text = format!(
                r#"(version: 14, name: "a", entities: [
                    (name: "g", visible: false, props: Some((kind: "guard", fields: [{field}])))])"#
            );
            write(root, "scenes/a.scene.ron", &text);
            write(
                root,
                "prefabs/post.prefab.ron",
                r#"(version: 12, root: (name: "post"))"#,
            );
            std::fs::remove_file(root.join("prefabs/unused.prefab.ron")).ok();
            check(root)
        };
        let want = format!("g: props {want}");
        assert_eq!(of(&r, "a.scene.ron"), [(Some(&[0][..]), want.as_str())]);
    }
}

/// What is wrong in one of the types of issue #326 (a choice, flags, a field of
/// a structure in a list, a reference to a block, a curve) is said once and
/// leads to the entity that has it, hidden or not. Without the project's schema
/// a name means nothing, and a field of a structure has one type in the project.
#[test]
fn a_problem_in_a_structure_leads_to_its_entity() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "assets/manifest.toml", "version = 1\n");
    let guard = |name: &str, more: &str, field: &str| {
        format!(r#"(name: "{name}", {more} props: Some((kind: "guard", fields: [{field}])))"#)
    };
    let scene = |name: &str, guards: &[String]| {
        let text = format!(
            r#"(version: 14, name: "{name}", entities: [
                (name: "yard", children: [{}]),
                (name: "gate", props: Some((kind: "door"))),
            ])"#,
            guards.join(", ")
        );
        write(root, &format!("scenes/{name}.scene.ron"), &text);
    };
    let at = |r: &Report, file: &str, want: &str| {
        let all = of(r, file);
        let mut of_it = all.iter().filter(|(_, m)| m.contains(want));
        let first = of_it.next().unwrap_or_else(|| panic!("{want}: {all:?}"));
        assert!(of_it.next().is_none(), "{want} said twice: {all:?}");
        first.0.map(<[usize]>::to_vec)
    };

    let schema = root.join("assets/props.schema.ron");
    write(
        root,
        "assets/props.schema.ron",
        r#"(version: 1, kinds: [(kind: "door"), (kind: "guard", fields: [
            (key: "mode", default: Enum("walk"), options: ["idle", "walk"]),
            (key: "hurt_by", default: Flags([]), options: ["fire"]),
            (key: "stops", default: Structs([]), fields: [
                (key: "wait", default: F32(1.0), min: 0.0),
                (key: "cue", default: Asset("")),
                (key: "opens", default: Block((entity: "")), block: "door"),
            ]),
            (key: "fade", default: Curve((keys: [(time: 0.0, value: 1.0)]))),
        ])])"#,
    );
    let hidden = "visible: false,";
    let cases = [
        (
            "",
            r#"(key: "mode", value: Enum("fly"))"#,
            "`mode` is `fly`",
        ),
        (
            "",
            r#"(key: "hurt_by", value: Flags(["mud"]))"#,
            "`hurt_by` is `mud`",
        ),
        (
            "",
            r#"(key: "stops", value: Structs([[], [(key: "wait", value: F32(-1.0))]]))"#,
            "`stops[1].wait` is -1",
        ),
        (
            "",
            r#"(key: "stops", value: Structs([[(key: "cue", value: Asset("sounds/none"))]]))"#,
            "`stops[0].cue` names the asset `sounds/none`",
        ),
        (
            "",
            r#"(key: "stops", value: Structs([[(key: "opens", value: Block((entity: "gate", nth: 1)))]]))"#,
            "`stops[0].opens` refers to `gate`, which has no block `door #2`",
        ),
        (
            "",
            r#"(key: "fade", value: Curve((keys: [])))"#,
            "`fade`: a curve needs",
        ),
        (
            hidden,
            r#"(key: "stops", value: Structs([[(key: "wait", value: F32(-2.0))]]))"#,
            "`stops[0].wait` is -2",
        ),
        (
            hidden,
            r#"(key: "mode", value: Enum("swim"))"#,
            "`mode` is `swim`",
        ),
    ];
    // (Siblings of one name: it alone leads to the first of them. What is said
    // of an asset has nothing else, so that one is named.)
    let guards = cases.iter().map(|(more, field, want)| {
        let name = if want.contains("asset") {
            "cue"
        } else {
            "guard"
        };
        guard(name, more, field)
    });
    scene("a", &guards.collect::<Vec<_>>());
    let r = check(root);
    for (i, (_, _, want)) in cases.iter().enumerate() {
        assert_eq!(at(&r, "a.scene.ron", want), Some(vec![0, i]), "{want}");
    }
    assert_eq!(r.errors().count(), cases.len(), "{:?}", r.problems);

    std::fs::remove_file(schema).unwrap();
    let wait = |v: &str| {
        let field = format!(r#"(key: "stops", value: Structs([[(key: "wait", value: {v})]]))"#);
        guard("late", "", &field)
    };
    let mode = guard("early", "", r#"(key: "mode", value: Enum("walk"))"#);
    scene("a", &[wait("F32(1.0)")]);
    scene("b", &[mode, wait("I32(1)")]);
    let r = check(root);
    let needs = "`mode` needs assets/props.schema.ron";
    assert_eq!(at(&r, "b.scene.ron", needs), Some(vec![0, 0]));
    let clash = "props `stops.wait` is i32, but `yard/late` in ";
    assert_eq!(at(&r, "b.scene.ron", clash), Some(vec![0, 1]));
    let clash = r.problems.iter().find(|p| p.message.contains(clash));
    let other = clash.unwrap().across.as_ref().unwrap();
    assert!(other.ends_with("scenes/a.scene.ron"), "{other:?}");
}

/// An effect nobody declared shows nothing: it is said once, with its entity,
/// on whatever platform plays it, and once of a prefab that has it. One that is
/// there is not, unless the scene loads none of its groups.
#[test]
fn an_effect_the_manifest_has_not_got_is_a_problem() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        "assets/manifest.toml",
        "version = 1\n\n[particles.fire]\nfile = \"fire.particles.ron\"\n\n\
         [particles.snow]\nfile = \"snow.particles.ron\"\ngroups = [\"winter\"]\n\n\
         [groups.winter]\n",
    );
    write(
        root,
        "prefabs/torch.prefab.ron",
        r#"(version: 13, root: (name: "stick", children: [
            (name: "flame", particles: Some((effect: "particles/fier")))]))"#,
    );
    write(
        root,
        "scenes/camp.scene.ron",
        r#"(version: 15, name: "camp", entities: [
            (name: "good", particles: Some((effect: "particles/fire"))),
            (name: "yard", children: [
                (name: "pit", particles: Some((effect: "particles/fire"))),
                (name: "pit", particles: Some((effect: "particles/smoke"))),
                (name: "torch", prefab: Some((path: "prefabs/torch"))),
            ]),
            (name: "web", particles: Some((effect: "particles/web")),
                platforms: (pc: Some((disabled: true)))),
            (name: "typo", particles: Some((effect: "sprites/fire"))),
            (name: "flakes", particles: Some((effect: "particles/snow"))),
        ])"#,
    );
    let r = check(root);
    let found = of(&r, "camp.scene.ron");
    let torch = of(&r, "torch.prefab.ron");
    assert_eq!(torch.len(), 1, "{torch:?}");
    assert_eq!(torch[0].0, Some(&[0, 0][..]));
    assert!(
        torch[0]
            .1
            .starts_with("stick/flame: plays `particles/fier`")
    );
    assert_eq!(r.problems.len(), found.len() + 1, "{:#?}", r.problems);
    let one = |part: &str| {
        let hits: Vec<_> = found.iter().filter(|(_, m)| m.contains(part)).collect();
        assert_eq!(hits.len(), 1, "{part}: {found:#?}");
        hits[0].0.unwrap().to_vec()
    };
    assert_eq!(one("`particles/smoke`"), [1, 1], "of two with one name");
    assert_eq!(one("`particles/fier`"), [1, 2], "a part is its instance's");
    assert_eq!(one("`particles/web`"), [2], "not on the PC");
    assert_eq!(one("`sprites/fire` is not a particle effect"), [3]);
    assert_eq!(found.len(), 4, "{found:#?}");

    // What the asset groups' check says of the same scene.
    let lib = Library::load(root);
    let text = std::fs::read_to_string(root.join("scenes/camp.scene.ron")).unwrap();
    let mut scene = trino_scene::Scene::from_ron(&text).unwrap();
    let manifest =
        trino_asset_pipeline::Manifest::load(&root.join("assets/manifest.toml")).unwrap();
    let says = |scene: &trino_scene::Scene| {
        let all = trino_asset_pipeline::groups::scene_problems(scene, &lib, &manifest);
        all.into_iter()
            .filter(|p| p.contains("particles/snow"))
            .count()
    };
    assert_eq!(says(&scene), 1, "nothing loads its group");
    scene.requires.push("winter".into());
    assert_eq!(says(&scene), 0);
}

/// What an instance adds is in no other file, so the scene answers for it; a
/// variant answers for its own changes, its base for the rest.
#[test]
fn what_an_instance_adds_and_what_a_variant_changes_is_checked_once() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "assets/tags.ron", TAGS);
    write(
        root,
        "assets/props.schema.ron",
        r#"(version: 1, kinds: [(kind: "bell", fields: [(key: "n", default: I32(1), max: 5.0)])])"#,
    );
    write(
        root,
        "prefabs/post.prefab.ron",
        r#"(version: 14, root: (name: "post", children: [
            (name: "bell", tags: ["bel"], props: Some((kind: "bell", fields: [(key: "n", value: I32(2))])))]))"#,
    );
    write(
        root,
        "prefabs/tall.prefab.ron",
        r#"(version: 14, base: (path: "prefabs/post", overrides: [
            (target: "bell", props: [(key: "n", value: I32(9))]),
            (target: "", added: [(name: "flag", tags: ["flg"])]),
        ]))"#,
    );
    write(
        root,
        "scenes/yard.scene.ron",
        r#"(version: 16, name: "yard", entities: [
            (name: "first"),
            (name: "p", prefab: Some((path: "prefabs/tall", overrides: [
                (target: "", added: [(name: "eye", camera: Some((fov: 0.0)), platforms: (pc: Some((disabled: true))))]),
                (target: "bell", added: [(name: "rope", visible: false,
                  props: Some((kind: "bell", fields: [(key: "n", value: I32(1)), (key: "n", value: I32(1))])), children: [
                    (name: "knot", camera: Some((fov: 0.0)), tags: ["knt"], transform: (pos: (1.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0), quat: (0.0, 0.0, 0.0, 0.0)),
                     props: Some((kind: "bell", fields: [(key: "n", value: I32(7))]))),
                    (name: "end", prefab: Some((path: "prefabs/post", overrides: [
                        (target: "", added: [(name: "tip", tags: ["tp"])])]))),
                ])]),
            ]))),
        ])"#,
    );
    let r = check(root);
    let said = |file: &str, part: &str| {
        let found = of(&r, file);
        let hits: Vec<_> = found.iter().filter(|(_, m)| m.contains(part)).collect();
        assert_eq!(hits.len(), 1, "{file}, {part}: {:#?}", r.problems);
        hits[0].0.map(|at| at.to_vec())
    };
    let yard = "yard.scene.ron";
    assert_eq!(said(yard, "`knt`"), Some(vec![1]), "its instance's");
    assert_eq!(said(yard, "`tp`"), Some(vec![1]));
    assert_eq!(
        said(yard, "p/post/bell/rope/knot: props `n` is 7"),
        Some(vec![1])
    );
    assert_eq!(
        said(yard, "p/post/bell/rope/knot: its `quat`"),
        Some(vec![1])
    );
    assert_eq!(
        said(yard, "rope: props has the key `n` twice"),
        Some(vec![1])
    );
    // Of no platform, drawn or not.
    for at in ["p/post/bell/rope/knot", "p/post/eye"] {
        let camera = format!("{at}: camera field of view 0");
        assert_eq!(said(yard, &camera), Some(vec![1]));
        assert!(
            !r.problems
                .iter()
                .any(|p| p.message.contains("] ") && p.message.contains(at))
        );
    }
    said("post.prefab.ron", "`bel`");
    said("tall.prefab.ron", "`flg`");
    said("tall.prefab.ron", "`n` is 9");
    // (And where the scene shows it, as any prefab's own.)
    said(yard, "p/post/bell: props `n` is 9");
    assert_eq!(r.problems.len(), 11, "{:#?}", r.problems);
}

/// What a variant says of nothing in its base is that file's mistake: not of
/// the variants of it, the prefabs and the scenes that have an instance.
#[test]
fn a_variants_mistakes_are_said_in_its_own_file_and_there_only() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let instance = |name: &str, of: &str| {
        format!("(name: \"{name}\", prefab: Some((path: \"prefabs/{of}\"))), ")
    };
    write(
        root,
        "prefabs/post.prefab.ron",
        r#"(version: 9, root: (name: "post", children: [(name: "arm")]))"#,
    );
    write(
        root,
        "prefabs/red.prefab.ron",
        r#"(version: 14, base: (path: "prefabs/post", overrides: [
            (target: "antenna", visible: Some(false)),
            (target: "arm", light: Some(Remove), tint: Some((1, 2, 3, 255)), props: [(key: "n", value: I32(9))]),
        ]))"#,
    );
    write(
        root,
        "prefabs/blue.prefab.ron",
        r#"(version: 14, base: (path: "prefabs/red"))"#,
    );
    let row = instance("in", "blue");
    let row = format!("(version: 9, root: (name: \"row\", children: [{row}]))");
    write(root, "prefabs/row.prefab.ron", &row);
    let all = ["red", "blue", "row"].map(|of| instance(of, of)).concat();
    let hidden = all.replace("prefab:", "visible: false, prefab:");
    let yard = format!("(version: 9, name: \"yard\", entities: [{all}{hidden}])");
    write(root, "scenes/yard.scene.ron", &yard);
    // Where only a console draws them, too.
    let off = "platforms: (pc: Some((disabled: true))), prefab:";
    let away = all.replace("prefab:", off);
    let away = format!("(version: 9, name: \"away\", entities: [{away}])");
    write(root, "scenes/away.scene.ron", &away);
    let r = check(root);
    let said = of(&r, "red.prefab.ron");
    for what in [
        "override target `antenna` not found",
        "removes its light, but it has none",
        "gives a tint to a part without a model",
        "sets props, but it has none",
    ] {
        let hits = said.iter().filter(|(_, m)| m.contains(what)).count();
        assert_eq!(hits, 1, "{what}: {said:#?}");
    }
    assert_eq!(r.problems.len(), 4, "{:#?}", r.problems);
}

/// What an entity carries is the same everywhere, and so is what is wrong with
/// it: said once, of no platform, whichever has the entity; one alone, a
/// console's bigger tier, none (it is hidden), or a prefab no scene uses.
#[test]
fn what_an_entity_carries_is_checked_wherever_it_is() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        "assets/manifest.toml",
        "version = 1\n\n[particles.fire]\nfile = \"fire.particles.ron\"\n",
    );
    let off = "Some((disabled: true))";
    let only = |on: &str| {
        let all = ["pc", "n64", "n3ds", "web", "n64_expanded", "n3ds_new"];
        let of = all.map(|p| {
            let v = if p == on { "Some(())" } else { off };
            format!("{p}: {v}")
        });
        format!("platforms: ({})", of.join(", "))
    };
    let mut places: Vec<(String, String)> = Vec::new();
    for on in ["pc", "n64", "n3ds", "web", "n64_expanded", "n3ds_new"] {
        places.push((on.to_string(), only(on)));
    }
    places.push(("hidden".into(), "visible: false".into()));
    let wrong = [
        (
            r#"particles: Some((effect: "sprites/x"))"#,
            "`sprites/x` is not a particle effect (`particles/<name>`)",
        ),
        (
            r#"particles: Some((effect: "particles/x"))"#,
            "plays `particles/x`, which the manifest does not declare (`[particles.x]` with its \
             `file`)",
        ),
        (
            "camera: Some((fov: 0.0))",
            "camera field of view 0: 1 to 170 degrees",
        ),
    ];
    for (place, how) in &places {
        for (what, want) in wrong {
            // (Beside one that is right, and under a parent.)
            let entities = format!(
                r#"(name: "ok", particles: Some((effect: "particles/fire")), camera: Some(()), {how}),
                (name: "up", children: [(name: "e", {what}, {how})])"#
            );
            let scene = format!(r#"(version: 15, name: "s", entities: [{entities}])"#);
            write(root, "scenes/s.scene.ron", &scene);
            write(
                root,
                "prefabs/unused.prefab.ron",
                &format!(r#"(version: 13, root: (name: "un", children: [{entities}]))"#),
            );
            let r = check(root);
            assert_eq!(
                of(&r, "s.scene.ron"),
                [(Some(&[1, 0][..]), format!("up/e: {want}").as_str())],
                "{place}"
            );
            assert_eq!(
                of(&r, "unused.prefab.ron"),
                [(Some(&[0, 1, 0][..]), format!("un/up/e: {want}").as_str())],
                "{place}"
            );
            assert_eq!(r.problems.len(), 2, "{place}: {:#?}", r.problems);
        }
    }
    // Other things that only the Web's variant has wrong are said too.
    write(
        root,
        "scenes/s.scene.ron",
        r#"(version: 11, name: "s", entities: [(name: "m", model: Some((path: "models/m")),
            platforms: (web: Some((material: Some("materials/gone")))))])"#,
    );
    let r = check(root);
    let want = "[web] m: unknown material `materials/gone`";
    assert_eq!(of(&r, "s.scene.ron"), [(Some(&[0][..]), want)]);
}

/// A tint, or a material, given to a part without a model did nothing in every
/// version, and a scene with one was baked. It still is, to the same bytes:
/// `scene check` warns, once, in the file that says it.
#[test]
fn a_tint_on_a_part_without_a_model_is_a_warning_and_no_more() {
    use trino_asset_pipeline::model::bake_scene_with_facts;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join("assets")).unwrap();
    let hook = r#"(version: 9, root: (name: "post", children: [(name: "hook")]))"#;
    write(root, "prefabs/post.prefab.ron", hook);
    let scene = |prefab: &str, overrides: &str| {
        format!(
            "(version: 9, name: \"s\", entities: [(name: \"a\", prefab: Some((path: \
             \"prefabs/{prefab}\", overrides: [{overrides}])))])"
        )
    };
    let baked = || {
        let at = root.join("assets");
        let file = "scenes/s.scene.ron";
        bake_scene_with_facts(&at, file, Default::default(), trino_scene::Target::Pc).unwrap()
    };
    write(root, "scenes/s.scene.ron", &scene("post", ""));
    let plain = baked();
    for given in [
        "tint: Some((1, 2, 3, 255))",
        "material: Some(\"materials/x\")",
    ] {
        let over = format!("(target: \"hook\", {given})");
        write(root, "scenes/s.scene.ron", &scene("post", &over));
        assert_eq!(baked(), plain, "{given}");
        let r = check(root);
        let [p] = &r.problems[..] else {
            panic!("{:?}", r.problems);
        };
        assert_eq!(
            (p.level, p.entity.as_deref()),
            (Level::Warning, Some(&[0][..]))
        );
        assert!(p.message.starts_with("a: override of `hook` gives a "));
        // Of a variant, in its own file and not in the scene's.
        let red = format!("(version: 14, base: (path: \"prefabs/post\", overrides: [{over}]))");
        write(root, "prefabs/red.prefab.ron", &red);
        write(root, "scenes/s.scene.ron", &scene("red", ""));
        assert_eq!(baked(), plain, "{given}");
        let r = check(root);
        assert_eq!((r.errors().count(), r.warnings().count()), (0, 1));
        assert_eq!(of(&r, "red.prefab.ron").len(), 1);
        std::fs::remove_file(root.join("prefabs/red.prefab.ron")).unwrap();
    }
    // What only the newer files can say does stop it.
    let over = "(target: \"hook\", light: Some(Remove))";
    let new = scene("post", over).replace("version: 9", "version: 16");
    write(root, "scenes/s.scene.ron", &new);
    let at = root.join("assets");
    let e = bake_scene_with_facts(
        &at,
        "scenes/s.scene.ron",
        Default::default(),
        trino_scene::Target::Pc,
    );
    assert!(e.unwrap_err().contains("removes its light"));
    assert_eq!(check(root).errors().count(), 1);
}

/// Issue #337: a level in several files is one scene, and what is wrong with
/// it is said where it is written.
#[test]
fn a_level_is_checked_whole_and_each_problem_is_in_its_own_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let part = |parts: &str| {
        let text = format!(
            r#"(version: 17, name: "valley", parts: [{parts}], entities: [
                (name: "gate", props: Some((kind: "gate", fields: [
                    (key: "to", value: Entity("pen/lever")),
                ]))),
                (name: "well", props: Some((kind: "well", fields: [
                    (key: "to", value: Entity("nowhere")),
                ]))),
            ])"#
        );
        write(root, "scenes/valley.scene.ron", &text);
    };
    part(r#""valley/north", "valley/river""#);
    write(
        root,
        "scenes/valley/north.scene.ron",
        r#"(version: 13, name: "north", entities: [
            (name: "rock"),
            (name: "pen", children: [
                (name: "lever", props: Some((kind: "lever", fields: [
                    (key: "gate", value: Entity("gate")),
                    (key: "boat", value: Entity("boats")),
                ]))),
            ]),
        ])"#,
    );
    write(
        root,
        "scenes/valley/river.scene.ron",
        r#"(version: 13, name: "river", entities: [
            (name: "boat", tags: ["hazrad"], props: Some((kind: "lever", fields: [
                (key: "gate", value: Text("gate")),
            ]))),
        ])"#,
    );
    write(root, "assets/tags.ron", TAGS);
    let r = check(root);
    let short = |found: Vec<(Option<&[usize]>, &str)>| -> Vec<(Vec<usize>, String)> {
        let cut = |m: &str| m.chars().take(44).collect::<String>();
        let at = |p: Option<&[usize]>| p.unwrap_or_default().to_vec();
        found.into_iter().map(|(p, m)| (at(p), cut(m))).collect()
    };
    let valley = short(of(&r, "valley.scene.ron"));
    assert_eq!(valley.len(), 1, "{valley:?}");
    assert_eq!(valley[0].0, [1]);
    assert!(valley[0].1.starts_with("well: "), "{valley:?}");
    // (The gate names an entity of the other file, and is right.)
    let north = short(of(&r, "north.scene.ron"));
    assert_eq!(north.len(), 1, "{north:?}");
    assert_eq!(north[0].0, [1, 0], "its place in its own file");
    assert!(north[0].1.starts_with("pen/lever: "), "{north:?}");
    let river = of(&r, "river.scene.ron");
    assert_eq!(river.len(), 2, "{river:?}");
    assert!(
        river.iter().all(|(at, _)| *at == Some(&[0][..])),
        "{river:?}"
    );
    assert!(r.problems.iter().all(|p| p.across.is_none()), "one scene");
    // One scene, three files, each read once.
    assert_eq!(r.scenes.len(), 1);
    assert_eq!(r.scenes[0], (root.join("scenes/valley.scene.ron"), 6));
    let mut files = r.files.clone();
    files.sort();
    assert_eq!(files, scene_files(root));

    // A part alone asks for its level, and says as much.
    let lib = Library::load(root);
    let mut one = Checker::new(root, &lib);
    one.scene_file(&root.join("./scenes/valley/river.scene.ron"));
    assert_eq!(one.report.problems, r.problems);

    // In two levels, its own mistakes once, and what each level breaks.
    write(
        root,
        "scenes/lake.scene.ron",
        r#"(version: 17, name: "lake", parts: ["valley/north"], entities: [])"#,
    );
    let two = check(root);
    assert_eq!(two.scenes.len(), 2);
    let north: Vec<&str> = of(&two, "north.scene.ron")
        .iter()
        .map(|(_, m)| *m)
        .collect();
    assert_eq!(north.len(), 2, "{north:?}");
    std::fs::remove_file(root.join("scenes/lake.scene.ron")).unwrap();

    // A part that is not there is said, and the rest still is.
    part(r#""valley/north", "valley/rivver""#);
    let r = check(root);
    let valley = of(&r, "valley.scene.ron");
    assert_eq!(valley.len(), 2, "{valley:?}");
    let gone = valley.iter().find(|(at, _)| at.is_none()).unwrap();
    assert!(
        gone.1.starts_with("part `valley/rivver`: cannot read"),
        "{gone:?}"
    );
    assert_eq!(of(&r, "north.scene.ron").len(), 1);
}

/// A level of two parts that each have a root called `rock`, at another index
/// in each file.
fn two_rocks(root: &Path, north: &str, south: &str) {
    let level = r#"(version: 17, name: "bay", parts: ["bay/north", "bay/south"], entities: [])"#;
    write(root, "scenes/bay.scene.ron", level);
    let part = |name: &str, roots: &str| {
        let text = format!(r#"(version: 13, name: "{name}", entities: [{roots}])"#);
        write(root, &format!("scenes/bay/{name}.scene.ron"), &text);
    };
    part("north", &format!(r#"(name: "rock"{north})"#));
    part(
        "south",
        &format!(r#"(name: "shore"), (name: "rock"{south})"#),
    );
}

/// Issue #337: two roots of one name in two files of a level. Whatever finds
/// the mistake, it is said in the file and at the place of the one that has
/// it, and of each when both have.
#[test]
fn a_problem_is_of_its_own_entity_and_not_of_the_other_of_that_name() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        "assets/manifest.toml",
        "version = 1\n[models.crate]\nfile = \"crate.glb\"\n\
         [models.big]\nfile = \"big.glb\"\nplatforms = [\"pc\", \"web\"]\n",
    );
    write(root, "assets/tags.ron", TAGS);
    write(
        root,
        "prefabs/post.prefab.ron",
        r#"(version: 11, root: (name: "post", children: [
            (name: "bell"), (name: "twin"), (name: "twin"),
            (name: "many", blocks: [
                (kind: "door", fields: [(key: "n", value: I32(1))]),
                (kind: "door", fields: [(key: "n", value: I32(1))]),
            ]),
        ]))"#,
    );
    write(
        root,
        "prefabs/loop.prefab.ron",
        r#"(version: 11, root: (name: "loop", children: [
            (name: "again", prefab: Some((path: "prefabs/loop"))),
        ]))"#,
    );
    let post =
        |over: &str| format!(r#", prefab: Some((path: "prefabs/post", overrides: [({over})]))"#);
    let props = |value: &str| {
        format!(r#", props: Some((kind: "k", fields: [(key: "to", value: {value})]))"#)
    };
    let hidden = |body: String| format!(", visible: false{body}");
    let turned = |y: &str, w: &str| {
        format!(
            ", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, {y}, 0.0),
                quat: (0.0, 0.0, 0.0, {w}), scale: (1.0, 1.0, 1.0))"
        )
    };
    let sources = [
        // (what finds it, a part of its message, the entity's own text)
        (
            "resolve: an override of nothing",
            "`bel` not found",
            post(r#"target: "bel", hidden: true"#),
        ),
        (
            "the file: an override of nothing, hidden",
            "`bel` not found",
            hidden(post(r#"target: "bel", hidden: true"#)),
        ),
        (
            "an override of the first of two",
            "the first of 2 parts",
            post(r#"target: "twin", hidden: true"#),
        ),
        (
            "an override of the first block",
            "the first of its 2 blocks",
            post(r#"target: "many", props: [(key: "n", value: I32(2))]"#),
        ),
        (
            "a tint on a part without a model",
            "gives a tint to a part",
            post(r#"target: "bell", tint: Some((1, 2, 3, 255))"#),
        ),
        (
            "two rotations that disagree",
            "degrees apart",
            turned("90.0", "1.0"),
        ),
        ("a rotation that is none", "`quat`", turned("0.0", "0.0")),
        (
            "a graph that is not there",
            "anim_graph `anim/none`",
            r#", model: Some((path: "models/crate")), anim_graph: Some((graph: "anim/none"))"#
                .into(),
        ),
        (
            "an asset the manifest has not got",
            "names the asset `models/x`",
            props(r#"Asset("models/x")"#),
        ),
        (
            "a model a platform has not got",
            "draws `models/big` on N64,",
            r#", model: Some((path: "models/big"))"#.into(),
        ),
        (
            "a reference to nothing",
            "refers to `nowhere`",
            props(r#"Entity("nowhere")"#),
        ),
        (
            "a reference that only a prefab's part may have",
            "props `to` refers to `./lid`",
            props(r#"Entities(["./lid", "./lid"])"#),
        ),
        (
            "a prefab that is not there",
            "`prefabs/none`",
            r#", prefab: Some((path: "prefabs/none"))"#.into(),
        ),
        (
            "a prefab that has itself",
            "rock/loop/again: prefab cycle",
            r#", prefab: Some((path: "prefabs/loop"))"#.into(),
        ),
        (
            "a reference of a console alone",
            "[n64] rock: props `to` refers to",
            props(r#"Entity("shed")"#),
        ),
        (
            "an effect the manifest has not got",
            "`particles/none`",
            r#", particles: Some((effect: "particles/none"))"#.into(),
        ),
        (
            "a tag that is not in the list",
            "tag `hazrad`",
            r#", tags: ["hazrad"]"#.into(),
        ),
    ];
    let north = ("north.scene.ron".to_string(), vec![0]);
    let south = ("south.scene.ron".to_string(), vec![1]);
    for (what, part, body) in sources {
        let said = |a: &str, b: &str| -> Vec<(String, Vec<usize>)> {
            two_rocks(root, a, b);
            // (One the N64 has not got, for the reference of a console.)
            let shed = r#"(version: 17, name: "bay", parts: ["bay/north", "bay/south"], entities: [
                (name: "shed", platforms: (n64: Some((disabled: true)))),
            ])"#;
            write(root, "scenes/bay.scene.ron", shed);
            let all = check(root).problems;
            let parsed = all.iter().all(|p| !p.message.contains("parse error"));
            assert!(parsed, "{what}: {all:#?}");
            let all = all.into_iter();
            all.filter(|p| p.message.contains(part))
                .map(|p| {
                    let file = p.file.unwrap().file_name().unwrap().to_owned();
                    assert_eq!(p.name, "rock", "{what}: {}", p.message);
                    (file.into_string().unwrap(), p.entity.unwrap())
                })
                .collect()
        };
        assert_eq!(said("", ""), [], "{what}");
        assert_eq!(said(&body, ""), from_ref(&north), "{what}: the first");
        assert_eq!(said("", &body), from_ref(&south), "{what}: the second");
        let both = [north.clone(), south.clone()];
        assert_eq!(said(&body, &body), both, "{what}: both");
        // Hidden, it is in no draw list and still in the file: found another
        // way than the one that is seen.
        if body.contains("prefab: ") && !body.contains("visible") {
            let hidden = format!(", visible: false{body}");
            assert_eq!(said(&body, &hidden), both, "{what}: one hidden");
            assert_eq!(said("", &hidden), from_ref(&south), "{what}: hidden");
        }
    }
}

/// What only a console's variant breaks is of the entity that has it, whatever
/// another of that name has on every platform. What is wrong in a prefab's own
/// file is of no entity, and a console that shows it first in another instance
/// has nothing to add; in a variant's, it is said there alone.
#[test]
fn what_a_console_adds_is_told_by_its_entity() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let material = r#"material: Some("materials/none")"#;
    let everywhere = format!(r#", model: Some((path: "models/crate", {material}))"#);
    let model = r#", model: Some((path: "models/crate"))"#;
    let on_n64 = format!("{model}, platforms: (n64: Some(({material})))");
    let said = |north: &str, south: &str| -> Vec<(String, String)> {
        two_rocks(root, north, south);
        let all = check(root).problems.into_iter();
        all.map(|p| {
            let file = p.file.as_deref().and_then(Path::file_name);
            let file = file.unwrap_or_default().to_string_lossy().into_owned();
            (file, p.message)
        })
        .collect()
    };
    let of = |all: &[(String, String)], file: &str, start: &str| -> usize {
        let here = all.iter().filter(|(f, _)| f == file);
        here.filter(|(_, m)| m.starts_with(start)).count()
    };
    let all = said(&everywhere, &on_n64);
    assert_eq!(of(&all, "north.scene.ron", "rock: "), 1, "{all:#?}");
    assert_eq!(of(&all, "south.scene.ron", "[n64] rock: "), 1, "{all:#?}");
    assert_eq!(of(&all, "north.scene.ron", "[n64]"), 0, "{all:#?}");

    write(
        root,
        "prefabs/post.prefab.ron",
        r#"(version: 11, root: (name: "post", children: [(name: "bell")]))"#,
    );
    write(
        root,
        "prefabs/tall.prefab.ron",
        r#"(version: 14, base: (path: "prefabs/post", overrides: [
            (target: "bel", hidden: true),
        ]))"#,
    );
    let tall = r#", prefab: Some((path: "prefabs/tall"))"#;
    let not_n64 = format!("{tall}, platforms: (n64: Some((disabled: true)))");
    let all = said(&not_n64, tall);
    let gone = of(&all, "tall.prefab.ron", "tall: override target `bel`");
    assert_eq!((gone, all.len()), (1, 1), "{all:#?}");

    // (A path from the scene's root is no mistake of a prefab opened alone: it
    // is told at the first instance that shows it.)
    write(
        root,
        "prefabs/tall.prefab.ron",
        r#"(version: 11, root: (name: "tall", props: Some((kind: "bell", fields: [
            (key: "to", value: Entity("yard/lever")),
        ]))))"#,
    );
    let all = said(&not_n64, tall);
    let path = |f: &str| {
        let on = |start: &str| of(&all, f, &format!("{start}prefab `prefabs/tall`: "));
        [on(""), on("[n64] ")]
    };
    let told = [path("north.scene.ron"), path("south.scene.ron")];
    assert_eq!(told, [[1, 0], [0, 0]], "{all:#?}");
}

/// A text with its paths written in one way: Windows has `\` in some of them.
fn slashed(text: impl ToString) -> String {
    text.to_string().replace('\\', "/")
}

/// The type of a kind's key across the files of a level: against another scene
/// it is said in the file that has it, and inside the level it is one problem.
#[test]
fn a_clash_of_types_is_in_the_file_of_the_part() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let n = |value: &str| {
        format!(r#", props: Some((kind: "k", fields: [(key: "n", value: {value})]))"#)
    };
    let other = |name: &str, value: &str| {
        let text = format!(
            r#"(version: 11, name: "{name}", entities: [(name: "{name}"{})])"#,
            n(value)
        );
        write(root, &format!("scenes/{name}.scene.ron"), &text);
        root.join(format!("scenes/{name}.scene.ron"))
    };
    let first = other("a", "F32(1.0)");
    two_rocks(root, "", &n("I32(1)"));
    let r = check(root);
    assert_eq!(r.problems.len(), 1, "{:#?}", r.problems);
    let clash = &r.problems[0];
    let south = root.join("scenes/bay/south.scene.ron");
    assert_eq!(clash.file.as_ref(), Some(&south));
    assert_eq!(clash.entity, Some(vec![1]));
    assert_eq!(clash.across.as_ref(), Some(&first));

    // Read after the level, the other scene has the problem, beside the part.
    std::fs::remove_file(&first).unwrap();
    let last = other("z", "F32(1.0)");
    let r = check(root);
    assert_eq!(r.problems.len(), 1, "{:#?}", r.problems);
    let clash = &r.problems[0];
    assert_eq!(clash.file.as_ref(), Some(&last));
    assert_eq!(clash.across.as_ref(), Some(&south));
    let names = slashed(format!("`rock` in {}", south.display()));
    assert!(slashed(&clash.message).contains(&names), "{clash}");

    // The level's own entity and a part's: `resolve` says it, of the part.
    std::fs::remove_file(&last).unwrap();
    let level = format!(
        r#"(version: 17, name: "bay", parts: ["bay/north", "bay/south"], entities: [
            (name: "own"{}),
        ])"#,
        n("I32(1)")
    );
    two_rocks(root, "", &n("F32(1.0)"));
    write(root, "scenes/bay.scene.ron", &level);
    let r = check(root);
    assert_eq!(r.problems.len(), 1, "{:#?}", r.problems);
    let clash = &r.problems[0];
    assert_eq!(clash.file.as_ref(), Some(&south));
    assert_eq!(clash.across, None);
}

/// A part in two levels: each says what it breaks, and a mistake of the part's
/// own is one problem of both. The text names the level only where there is
/// more than one.
#[test]
fn a_part_of_two_levels_says_which_of_them_has_the_problem() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "assets/tags.ron", TAGS);
    let level = |name: &str, roots: &str| {
        let text =
            format!(r#"(version: 17, name: "{name}", parts: ["parts/gate"], entities: [{roots}])"#);
        write(root, &format!("scenes/{name}.scene.ron"), &text);
    };
    level("bay", r#"(name: "lever")"#);
    write(
        root,
        "scenes/parts/gate.scene.ron",
        r#"(version: 13, name: "gate", entities: [
            (name: "gate", tags: ["hazrad"], props: Some((kind: "gate", fields: [
                (key: "to", value: Entity("lever")),
            ]))),
        ])"#,
    );
    let bay = root.join("scenes/bay.scene.ron");
    let lake = root.join("scenes/lake.scene.ron");
    // In one level: known, and not in the text.
    let r = check(root);
    assert_eq!(r.problems.len(), 1, "{:#?}", r.problems);
    let own = r.problems[0].clone();
    assert_eq!(
        (own.levels.as_slice(), own.shared),
        (&[bay.clone()][..], false)
    );
    assert!(
        own.to_string().ends_with("(did you mean `hazard`?)"),
        "{own}"
    );

    level("lake", "");
    let r = check(root);
    assert_eq!(r.problems.len(), 2, "{:#?}", r.problems);
    let both = r.problems.iter().find(|p| p.message.contains("hazrad"));
    let both = both.unwrap();
    assert_eq!(both.levels, [bay.clone(), lake.clone()]);
    let text = slashed(format!(
        "(in the levels {}, {})",
        bay.display(),
        lake.display()
    ));
    assert!(slashed(both).ends_with(&text), "{both}");
    let broken = r.problems.iter().find(|p| p.message.contains("`lever`"));
    let broken = broken.unwrap();
    assert_eq!(broken.levels, from_ref(&lake), "the bay has a lever");
    let text = slashed(format!("(in the level {})", lake.display()));
    assert!(slashed(broken).ends_with(&text), "{broken}");

    // One of them alone: the part is known to be in another.
    let lib = Library::load(root);
    let mut one = Checker::new(root, &lib);
    one.scene_file(&lake);
    let one = one.report;
    assert_eq!(one.problems.len(), 2);
    assert!(
        one.problems
            .iter()
            .all(|p| p.shared && p.levels == [lake.clone()])
    );
    // And a problem of the level's own file has no level to name.
    level("lake", r#"(name: "post", tags: ["dor"])"#);
    let r = check(root);
    let own = r.problems.iter().find(|p| p.file.as_ref() == Some(&lake));
    let own = own.unwrap();
    assert!(own.levels.is_empty() && !own.shared, "{own:?}");
}

/// One entity with the same mistake two times has two problems, in one level or
/// in more, and each names all the levels that have it.
#[test]
fn a_mistake_twice_in_one_entity_names_the_same_levels() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    two_rocks(
        root,
        "",
        r#", model: Some((path: "models/crate", materials: ["materials/none", "materials/none"]))"#,
    );
    let one = check(root).problems;
    let slots = one.len();
    assert!(slots >= 2, "{one:#?}");
    for name in ["lake", "valley"] {
        let text = format!(
            r#"(version: 17, name: "{name}", parts: ["bay/south", "bay/north"], entities: [])"#
        );
        write(root, &format!("scenes/{name}.scene.ron"), &text);
    }
    let r = check(root);
    assert_eq!(r.problems.len(), slots, "{:#?}", r.problems);
    let levels = ["bay", "lake", "valley"].map(|n| root.join(format!("scenes/{n}.scene.ron")));
    for p in &r.problems {
        assert_eq!(p.levels, levels, "{p}");
    }
}

/// A part that is no scene is wrong in its own file, once; one that is not
/// there, or is no part, is wrong in the list.
#[test]
fn a_part_that_does_not_parse_is_the_parts_mistake() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    two_rocks(root, "", "");
    let south = root.join("scenes/bay/south.scene.ron");
    std::fs::write(&south, "(version: 13, name: \"south\", entities: [").unwrap();
    let two = r#"(version: 17, name: "lake", parts: ["bay/south", "bay/gone"], entities: [])"#;
    write(root, "scenes/lake.scene.ron", two);
    let r = check(root);
    assert_eq!(r.problems.len(), 2, "{:#?}", r.problems);
    let parse = r.problems.iter().find(|p| p.file.as_ref() == Some(&south));
    let parse = parse.unwrap();
    assert!(parse.message.starts_with("scene parse error"), "{parse}");
    assert_eq!(
        parse.to_string().matches("south.scene.ron").count(),
        1,
        "{parse}"
    );
    assert_eq!(parse.levels.len(), 2, "one mistake, seen from both");
    let gone = of(&r, "lake.scene.ron");
    assert!(
        gone[0].1.starts_with("part `bay/gone`: cannot read"),
        "{gone:?}"
    );
    assert!(r.files.iter().all(|f| f.is_file()), "{:?}", r.files);
}

/// A level that does not parse has its parts still: they are not taken for
/// scenes of their own, with mistakes they have not got, and it is said that
/// nobody looked at them. In another level they are checked as ever. A part that
/// is not even text is wrong in its own file, like one that does not parse.
#[test]
fn a_level_that_does_not_parse_has_no_false_mistakes_in_its_parts() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let gate = r#", props: Some((kind: "k", fields: [(key: "to", value: Entity("lever"))]))"#;
    two_rocks(root, "", gate);
    let bay = root.join("scenes/bay.scene.ron");
    // (The comma after the list is what is missing.)
    let text = r#"(version: 17, name: "bay", parts: ["bay/north", "bay/south"] entities: [(name: "lever")])"#;
    std::fs::write(&bay, text).unwrap();
    let r = check(root);
    assert_eq!(r.problems.len(), 1, "{:#?}", r.problems);
    let own = &r.problems[0];
    assert_eq!(own.file.as_ref(), Some(&bay));
    assert!(own.message.starts_with("scene parse error"), "{own}");
    let unchecked = "(its parts are not checked in it until this is mended)";
    assert!(own.message.ends_with(unchecked), "{own}");
    assert_eq!(r.files, from_ref(&bay), "what was looked at");
    // In the list itself too, and with a level in it, which is in no other: that
    // one is checked by itself.
    let pond = r#"(version: 17, name: "pond", parts: ["pond/reeds"], entities: [])"#;
    write(root, "scenes/pond.scene.ron", pond);
    let reeds = r#"(version: 11, name: "reeds", entities: [(name: "reed")])"#;
    write(root, "scenes/pond/reeds.scene.ron", reeds);
    for list in [
        r#"parts: ["pond, "bay/north", "bay/south"],"#,
        r#"parts: [pond", "bay/north", "bay/south"],"#,
        r#"parts: ["pond", bay/north, "bay/south"],"#,
        r#"parts ["pond", "bay/north", "bay/south"],"#,
        r#"parts: ["pond", "bay/north" /* (a "bay */, "bay/south"]"#,
    ] {
        let text = format!(r#"(version: 17, name: "bay", {list} entities: [(name: "lever")])"#);
        std::fs::write(&bay, text).unwrap();
        let r = check(root);
        assert_eq!(r.problems.len(), 1, "{list}: {:#?}", r.problems);
        assert_eq!(r.problems[0].file.as_ref(), Some(&bay), "{list}");
        assert!(r.problems[0].message.ends_with(unchecked), "{list}");
        let names = ["bay", "pond", "pond/reeds"];
        let files = names.map(|n| root.join(format!("scenes/{n}.scene.ron")));
        assert_eq!(r.files, files, "{list}");
        // Whichever is asked for.
        let lib = Library::load(root);
        let mut c = Checker::new(root, &lib);
        c.scene_file(&files[1]);
        assert_eq!(c.report.files, files, "{list}");
    }
    std::fs::remove_file(root.join("scenes/pond.scene.ron")).unwrap();
    std::fs::remove_file(root.join("scenes/pond/reeds.scene.ron")).unwrap();
    std::fs::write(&bay, text).unwrap();
    // A scene with no parts has nothing to add.
    let alone = root.join("scenes/alone.scene.ron");
    std::fs::write(&alone, "(version: 11").unwrap();
    let r = check(root);
    let own = r.problems.iter().find(|p| p.file.as_ref() == Some(&alone));
    assert!(!own.unwrap().message.contains("parts"), "{own:?}");
    std::fs::remove_file(&alone).unwrap();

    // Another level lists one of them, and the broken one too; read before the
    // bay itself is, or after it.
    for name in ["aqua", "lake"] {
        let other =
            format!(r#"(version: 17, name: "{name}", parts: ["bay", "bay/south"], entities: [])"#);
        let file = format!("scenes/{name}.scene.ron");
        write(root, &file, &other);
        let r = check(root);
        assert_eq!(r.problems.len(), 2, "{name}: {:#?}", r.problems);
        let own = r.problems.iter().filter(|p| p.file.as_ref() == Some(&bay));
        assert_eq!(own.count(), 1, "{name}, once: {:#?}", r.problems);
        let gate = r.problems.iter().find(|p| p.message.contains("`lever`"));
        let gate = gate.unwrap();
        assert_eq!(gate.levels, [root.join(&file)]);
        assert!(gate.shared, "the bay has it too");
        std::fs::remove_file(root.join(file)).unwrap();
    }

    let south = root.join("scenes/bay/south.scene.ron");
    std::fs::write(&bay, text.replace("] entities", "], entities")).unwrap();
    std::fs::write(&south, b"(version: 13, name: \"\xff\")").unwrap();
    let r = check(root);
    assert_eq!(r.problems.len(), 1, "{:#?}", r.problems);
    let own = &r.problems[0];
    assert_eq!(own.file.as_ref(), Some(&south));
    assert!(own.message.starts_with("cannot read: "), "{own}");
    assert_eq!(own.levels, [bay]);
}

/// A level another one lists is refused there and is a level still: its own
/// entities and its parts' are checked, whichever file is asked for.
#[test]
fn a_level_listed_as_a_part_is_checked_by_itself_too() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "assets/tags.ron", TAGS);
    let files = [
        ("whole", r#""inner", "whole""#),
        ("inner", r#""deep", "whole""#),
        ("deep", ""),
    ];
    for (name, parts) in files {
        let text = format!(
            r#"(version: 17, name: "{name}", parts: [{parts}], entities: [
                (name: "{name}-own", tags: ["not-{name}"]),
            ])"#
        );
        write(root, &format!("scenes/{name}.scene.ron"), &text);
    }
    let lib = Library::load(root);
    let ask = |file: &str| {
        let mut c = Checker::new(root, &lib);
        c.scene_file(&root.join(format!("scenes/{file}.scene.ron")));
        c.report
    };
    for file in ["whole", "inner"] {
        let r = ask(file);
        let has = |part: &str| {
            r.problems
                .iter()
                .filter(|p| p.message.contains(part))
                .count()
        };
        for (name, _) in files {
            assert_eq!(
                has(&format!("`not-{name}`")),
                1,
                "{file}, {name}: {:#?}",
                r.problems
            );
        }
        assert_eq!(has("part `inner`: "), 1, "{file}: {:#?}", r.problems);
        assert_eq!(has("has parts of its own"), 2, "each lists the other");
        assert_eq!(r.scenes.len(), 2, "{file}: {:?}", r.scenes);
        assert_eq!(r.files.len(), 3, "{file}: {:?}", r.files);
    }
    let r = ask("deep");
    let own: Vec<_> = r
        .scenes
        .iter()
        .map(|(f, _)| f.file_name().unwrap())
        .collect();
    assert_eq!(own[0], "inner.scene.ron", "its level: {own:?}");
}

/// A level that is not under `scenes/` is found from its parts, as it is from
/// itself; a file that is in no project is checked alone.
#[test]
fn a_part_outside_the_scenes_folder_has_its_level_checked() {
    let tmp = tempfile::tempdir().unwrap();
    let root = &tmp.path().join("game");
    write(
        root,
        "scenes/main.scene.ron",
        r#"(version: 11, name: "main")"#,
    );
    let level =
        r#"(version: 17, name: "bay", parts: ["far/away/north"], entities: [(name: "lever")])"#;
    let part = r#"(version: 13, name: "north", entities: [(name: "gate", props: Some((
        kind: "gate", fields: [(key: "to", value: Entity("lever"))],
    )))])"#;
    for folder in ["", "levels/"] {
        write(root, &format!("{folder}bay.scene.ron"), level);
        write(root, &format!("{folder}far/away/north.scene.ron"), part);
        let lib = Library::load(root);
        let mut c = Checker::new(root, &lib);
        c.scene_file(&root.join(format!("{folder}far/away/north.scene.ron")));
        assert_eq!(c.report.problems, [], "{folder}");
        let bay = root.join(format!("{folder}bay.scene.ron"));
        assert_eq!(
            c.report.scenes,
            [(bay, 2)],
            "{folder}: named as the project's files are"
        );
    }
    // Beside the project: alone, though a level above it lists it.
    write(
        tmp.path(),
        "out.scene.ron",
        &level.replace("far/away/north", "game2/north"),
    );
    write(tmp.path(), "game2/north.scene.ron", part);
    let lib = Library::load(root);
    let mut c = Checker::new(root, &lib);
    c.scene_file(&tmp.path().join("game2/north.scene.ron"));
    assert_eq!(c.report.scenes.len(), 1);
    assert_eq!(c.report.problems.len(), 1, "{:#?}", c.report.problems);
}

/// A file is itself however it is written: asked for by another path it is
/// not checked twice, and its level is found.
#[test]
fn a_file_is_one_file_under_every_path() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    two_rocks(root, "", "");
    let lib = Library::load(root);
    let dotted = root.join("scenes/bay/../../scenes");
    for (root, folder) in [
        (root.to_path_buf(), dotted.clone()),
        (root.join("scenes/.."), root.join("scenes")),
        (root.join("."), root.join("scenes")),
    ] {
        let mut c = Checker::new(&root, &lib);
        c.scene_file(&folder.join("bay/south.scene.ron"));
        c.scene_file(&folder.join("./bay.scene.ron"));
        for file in scene_files(&root) {
            c.scene_file(&file);
        }
        assert_eq!(c.report.scenes.len(), 1, "{root:?}: {:?}", c.report.scenes);
        assert_eq!(c.report.files.len(), 3, "{root:?}: {:?}", c.report.files);
    }
    // A scene that is not on disk yet is one of the files of the report.
    let mut c = Checker::new(root, &lib);
    let new = root.join("scenes/new.scene.ron");
    c.scene(&new, &trino_scene::Scene::new("new"));
    assert_eq!(c.report.files, [new]);
}

/// A part listed through a link is in the level, under both its names.
#[cfg(unix)]
#[test]
fn a_part_listed_by_a_link_has_its_level_checked() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let level = r#"(version: 17, name: "bay", parts: ["link"], entities: [(name: "lever")])"#;
    write(root, "scenes/bay.scene.ron", level);
    write(
        root,
        "scenes/gate.scene.ron",
        r#"(version: 13, name: "gate", entities: [(name: "gate", props: Some((
            kind: "gate", fields: [(key: "to", value: Entity("lever"))],
        )))])"#,
    );
    let link = root.join("scenes/link.scene.ron");
    std::os::unix::fs::symlink("gate.scene.ron", link).unwrap();
    let r = check(root);
    assert_eq!(r.problems, []);
    assert_eq!(r.scenes.len(), 1, "{:?}", r.scenes);
}

/// A part with a mistake in its text, listed by one level and through a link by
/// another: one mistake, in the file as it was first looked at.
#[cfg(unix)]
#[test]
fn a_broken_part_under_two_names_is_one_mistake() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for (name, part) in [("a", "p"), ("b", "sub/p")] {
        let level = format!(r#"(version: 17, name: "{name}", parts: ["{part}"], entities: [])"#);
        write(root, &format!("scenes/{name}.scene.ron"), &level);
    }
    write(root, "scenes/p.scene.ron", "(version: 11, name: ");
    std::fs::create_dir(root.join("scenes/sub")).unwrap();
    let link = root.join("scenes/sub/p.scene.ron");
    std::os::unix::fs::symlink("../p.scene.ron", link).unwrap();
    let r = check(root);
    assert_eq!(r.problems.len(), 1, "{:#?}", r.problems);
    let own = &r.problems[0];
    let file = |name: &str| root.join(format!("scenes/{name}.scene.ron"));
    assert_eq!(own.file, Some(file("p")));
    assert_eq!(own.levels, [file("a"), file("b")]);
}

/// A level under another name. Beside it, it is that level: its parts are in one.
/// In another folder the names of its list lead to other files, and those are
/// checked like any.
#[cfg(unix)]
#[test]
fn a_link_to_a_level_is_that_level_only_with_the_same_parts() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "assets/tags.ron", TAGS);
    let level =
        r#"(version: 17, name: "l", parts: ["p"], entities: [(name: "own", tags: ["dor"])])"#;
    write(root, "scenes/l.scene.ron", level);
    let part = |file: &str, tag: &str| {
        let text = format!(r#"(version: 11, name: "p", entities: [(name: "p", tags: ["{tag}"])])"#);
        write(root, file, &text);
    };
    part("scenes/p.scene.ron", "hazrad");
    symlink("l.scene.ron", root.join("scenes/again.scene.ron")).unwrap();
    let r = check(root);
    assert_eq!(r.problems.len(), 2, "{:#?}", r.problems);
    assert!(r.problems.iter().all(|p| !p.shared), "{:#?}", r.problems);
    assert_eq!((r.scenes.len(), r.files.len()), (1, 2));

    std::fs::remove_file(root.join("scenes/again.scene.ron")).unwrap();
    part("scenes/sub/p.scene.ron", "hasard");
    symlink("../l.scene.ron", root.join("scenes/sub/l.scene.ron")).unwrap();
    let r = check(root);
    let said = |what: &str| -> Vec<String> {
        let all = r.problems.iter().filter(|p| p.message.contains(what));
        all.map(|p| {
            let file = p.file.as_ref().unwrap().strip_prefix(root).unwrap();
            format!("{} {}", file.display(), p.shared)
        })
        .collect()
    };
    assert_eq!(said("`hazrad`"), ["scenes/p.scene.ron false"]);
    assert_eq!(said("`hasard`"), ["scenes/sub/p.scene.ron false"]);
    assert_eq!(said("`dor`"), ["scenes/l.scene.ron false"], "one file");
    assert_eq!((r.scenes.len(), r.files.len()), (2, 3));

    // With the same part there, reached by a link too, it is the same level; and
    // so is a link to a scene that has none.
    let sub = root.join("scenes/sub/p.scene.ron");
    std::fs::remove_file(&sub).unwrap();
    symlink("../p.scene.ron", &sub).unwrap();
    let r = check(root);
    assert_eq!(r.problems.len(), 2, "{:#?}", r.problems);
    assert!(r.problems.iter().all(|p| !p.shared), "{:#?}", r.problems);
    assert_eq!((r.scenes.len(), r.files.len()), (1, 2));

    // Two levels that list one file by two names: its mistake is one.
    write(
        root,
        "scenes/other.scene.ron",
        r#"(version: 17, name: "other", parts: ["sub/p"], entities: [])"#,
    );
    let r = check(root);
    let tag = r.problems.iter().filter(|p| p.message.contains("`hazrad`"));
    let tag: Vec<_> = tag.collect();
    assert_eq!(tag.len(), 1, "{:#?}", r.problems);
    assert_eq!(tag[0].levels.len(), 2, "{:#?}", tag[0]);
}

/// Scenes with products share one bake of a model per platform (issue #381):
/// N scenes cost no N bakes.
#[test]
fn a_model_is_baked_once_for_all_the_scenes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        "assets/manifest.toml",
        "version = 1\n[models.wall]\nfile = \"wall.prim.ron\"\n",
    );
    write(
        root,
        "assets/shared/wall.prim.ron",
        "(version: 1, shape: Box(size: (4.0, 3.0, 0.2)))",
    );
    write(root, "assets/materials/mark.material.ron", "(version: 1)");
    let scene = r#"(version: 18, name: "s", entities: [
        (name: "wall", static: true, model: Some((path: "models/wall"))),
        (name: "mark", decal: Some((material: "materials/mark", size: (1.0, 1.0, 1.0)))),
    ])"#;
    write(root, "scenes/one.scene.ron", scene);
    let lib = Library::load(root);
    let mut check = Checker::new(root, &lib);
    check.scene_file(&root.join("scenes/one.scene.ron"));
    let one = check.baked_models();
    // The PC's, the Web's, the N64's and the 3DS's.
    assert_eq!(one, 4, "{:?}", check.report.problems);
    write(root, "scenes/two.scene.ron", scene);
    check.scene_file(&root.join("scenes/two.scene.ron"));
    assert_eq!(check.baked_models(), one);
}

/// A project that ships a console is told which surfaces it draws flat
/// (issue #366); one that ships none is told nothing.
#[test]
fn a_parallax_is_said_to_be_flat_on_the_consoles() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let material = "(version: 1, maps: (height: \"sprites/stone_h\"), \
                    parallax: (depth_mm: 30))";
    write(root, "assets/materials/stone.material.ron", material);
    write(
        root,
        "assets/manifest.toml",
        "version = 1\n[sprites.stone_h]\nfile = \"stone_h.png\"\nkind = \"height\"\n",
    );
    let said = |platforms: &str| {
        write(
            root,
            "trino.toml",
            &format!("[project]\nname = \"p\"\nplatforms = {platforms}\n"),
        );
        let problems = check(root).problems;
        let all: Vec<_> = problems.into_iter().map(|p| p.message).collect();
        let flat = all.iter().filter(|m| m.contains("without the parallax"));
        (flat.count(), all)
    };
    let (flat, all) = said("[\"pc\", \"n64\"]");
    assert_eq!(flat, 1, "{all:?}");
    assert_eq!(said("[\"pc\", \"web\"]").0, 0);
}

/// A portal name that fits two cells is said, with the portal's name, and
/// refuses nothing (issue #360).
#[test]
fn an_ambiguous_portal_name_is_a_warning_of_the_portal() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let room = |name: &str, x: f32| {
        format!(
            "(name: \"{name}\", transform: (pos: ({x:?}, 0.0, 0.0), \
             rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), \
             vis: Some(Cell(size: (4.0, 4.0, 4.0))))"
        )
    };
    let scene = format!(
        "(version: 13, name: \"s\", entities: [
            (name: \"east\", children: [{}]),
            (name: \"west\", children: [{}]),
            {},
            (name: \"door\", vis: Some(Portal(size: (0.2, 2.0, 1.0), a: \"hall\", b: \"yard\"))),
        ])",
        room("hall", 0.0),
        room("hall", 8.0),
        room("yard", 4.0),
    );
    write(root, "scenes/s.scene.ron", &scene);
    let r = check(root);
    let [p] = &r.problems[..] else {
        panic!("{:?}", r.problems);
    };
    assert_eq!(
        (p.level, p.entity.as_deref(), p.resolved),
        (Level::Warning, Some(&[3][..]), true)
    );
    assert!(
        p.message.starts_with(
            "door: portal name `hall` fits the cells `east/hall`, `west/hall` — it joins"
        ),
        "{}",
        p.message
    );
}

/// Issue #381: a project is checked for the platforms it builds
/// (`trino.toml [project] platforms`), the engine's own folder, which has no
/// `trino.toml`, for all.
#[test]
fn only_the_platforms_a_project_builds_are_asked_for() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        "assets/manifest.toml",
        "version = 1\n[models.big]\nfile = \"big.glb\"\nplatforms = [\"pc\", \"n64\"]\n",
    );
    write(
        root,
        "scenes/yard.scene.ron",
        r#"(version: 11, name: "yard", entities: [
            (name: "big", model: Some((path: "models/big"))),
            (name: "web-only", platforms: (web: Some((material: Some("materials/gone")))),
             model: Some((path: "models/big"))),
        ])"#,
    );
    let said = |root: &Path| {
        let r = check(root);
        let all: Vec<String> = r.problems.iter().map(|p| p.message.clone()).collect();
        all.join("\n")
    };
    let all = said(root);
    assert!(all.contains("on 3DS") && all.contains("[web]"), "{all}");

    let toml = |platforms: &str| format!("[project]\nname = \"p\"\ntitle = \"P\"\n{platforms}");
    write(root, "trino.toml", &toml("platforms = [\"pc\", \"n64\"]\n"));
    assert_eq!(said(root), "", "neither the 3DS nor the Web is built");

    write(root, "trino.toml", &toml(""));
    let three = said(root);
    assert!(
        three.contains("on 3DS") && !three.contains("[web]"),
        "without the field: pc, n64 and 3ds: {three}"
    );

    write(root, "trino.toml", &toml("platforms = [\"web\"]\n"));
    let web = said(root);
    assert!(web.contains("[web]") && !web.contains("3DS"), "{web}");
}

/// Issue #381: a camera under the ground photographs a house in the air
/// (a surface seen from behind is not drawn), and nothing said so.
#[test]
fn a_camera_under_the_ground_or_inside_a_solid_is_named() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        "assets/manifest.toml",
        "version = 1\n[models.ground]\nfile = \"models/ground.prim.ron\"\n\
         [models.rock]\nfile = \"models/rock.prim.ron\"\n",
    );
    write(
        root,
        "assets/shared/models/ground.prim.ron",
        "(shape: Plane(size: (20.0, 20.0)))",
    );
    write(
        root,
        "assets/shared/models/rock.prim.ron",
        "(shape: Box(size: (4.0, 4.0, 4.0)))",
    );
    write(
        root,
        "assets/materials/both.material.ron",
        "(version: 1, double_sided: true)",
    );

    let ground =
        |more: &str| format!(r#"(name: "terrain", model: Some((path: "models/ground"{more})))"#);
    let warnings = |eye: &str, entities: &str| -> Vec<(Option<Vec<usize>>, String)> {
        write(
            root,
            "scenes/yard.scene.ron",
            &format!(
                r#"(version: 11, name: "yard",
                    environment: (camera: (eye: {eye}, target: (0.0, 0.0, 5.0), fov: 60.0)),
                    entities: [{entities}])"#
            ),
        );
        let r = check(root);
        let errors: Vec<_> = r.errors().map(|p| p.message.clone()).collect();
        assert_eq!(errors, Vec::<String>::new());
        r.warnings()
            .map(|p| (p.entity.clone(), p.message.clone()))
            .collect()
    };
    let none: Vec<(Option<Vec<usize>>, String)> = Vec::new();

    // Under the ground, and above it.
    let got = warnings("(0.0, -2.0, 0.0)", &ground(""));
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0].0, Some(vec![0]));
    assert!(
        got[0].1.starts_with("terrain: the scene's camera"),
        "{got:?}"
    );
    assert!(got[0].1.contains("under it"), "{got:?}");
    assert_eq!(warnings("(0.0, 2.0, 0.0)", &ground("")), none);
    // Beside the ground there is nothing over the camera.
    assert_eq!(warnings("(30.0, -2.0, 0.0)", &ground("")), none);
    // A surface drawn from both sides hides nothing.
    let both = r#", material: Some("materials/both")"#;
    assert_eq!(warnings("(0.0, -2.0, 0.0)", &ground(both)), none);

    // A room: a floor, and a ceiling that looks down. And a roof seen only
    // from outside over a floor is a house with no ceiling, not the
    // underground.
    let ceiling = format!(
        "{}, {}",
        ground(""),
        r#"(name: "ceiling", transform: (pos: (0.0, 3.0, 0.0), rot: (180.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            model: Some((path: "models/ground")))"#
    );
    assert_eq!(warnings("(0.0, 1.5, 0.0)", &ceiling), none);
    let roof = format!(
        "{}, {}",
        ground(""),
        r#"(name: "roof", transform: (pos: (0.0, 3.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/ground")))"#
    );
    assert_eq!(warnings("(0.0, 1.5, 0.0)", &roof), none);

    // Inside a closed model.
    let rock = r#"(name: "rock", model: Some((path: "models/rock")))"#;
    let got = warnings("(0.0, 0.0, 0.0)", rock);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].1.starts_with("rock: the scene's camera"), "{got:?}");
    assert_eq!(warnings("(0.0, 3.0, 0.0)", rock), none);

    // Inside a solid, which need not be drawn; a trigger is no solid.
    let wall = |more: &str| {
        format!(r#"(name: "wall", collider: Some((shape: Box(size: (2.0, 2.0, 2.0)){more})))"#)
    };
    let got = warnings("(0.0, 0.5, 0.0)", &wall(""));
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0].0, Some(vec![0]));
    assert!(got[0].1.contains("inside its collider"), "{got:?}");
    assert_eq!(warnings("(0.0, 0.5, 0.0)", &wall(", trigger: true")), none);
    assert_eq!(warnings("(0.0, 1.5, 0.0)", &wall("")), none);

    // A camera entity too, but not inside the body that carries it.
    let head = |parent: &str| {
        format!(
            r#"(name: "{parent}", collider: Some((shape: Box(size: (1.0, 2.0, 1.0)))), children: [
                (name: "eye", transform: (pos: (0.0, 0.5, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), camera: Some((fov: 60.0)))])"#
        )
    };
    assert_eq!(warnings("(0.0, 5.0, -8.0)", &head("player")), none);
    let buried = format!(
        "{}, {}",
        ground(""),
        r#"(name: "cctv", transform: (pos: (0.0, -1.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), camera: Some((fov: 60.0)))"#
    );
    let got = warnings("(0.0, 5.0, -8.0)", &buried);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(
        got[0].1.starts_with("terrain: the camera `cctv`"),
        "{got:?}"
    );
}
#[test]
fn a_gap_in_the_shell_of_a_house_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let scene = |turn: f32, b_at: f32, door_at: f32| {
        format!(
            "(version: 18, name: \"s\", entities: [
                (name: \"street\", transform: (pos: (0.0, 40.0, 0.0), rot: (0.0, 0.0, 0.0),
                    scale: (1.0, 1.0, 1.0)), vis: Some(Cell(size: (1.0, 1.0, 1.0), exterior: true))),
                (name: \"house\", transform: (pos: (3.0, 0.0, 1.0), rot: (0.0, {turn:?}, 0.0),
                    scale: (1.0, 1.0, 1.0)), children: [
                    (name: \"a\", vis: Some(Cell(size: (4.0, 3.0, 4.0)))),
                    (name: \"b\", transform: (pos: ({b_at:?}, 0.0, 0.0), rot: (0.0, 0.0, 0.0),
                        scale: (1.0, 1.0, 1.0)), vis: Some(Cell(size: (4.0, 3.0, 4.0)))),
                    (name: \"door\", transform: (pos: ({door_at:?}, 0.0, 0.0), rot: (0.0, 0.0, 0.0),
                        scale: (1.0, 1.0, 1.0)),
                        vis: Some(Portal(size: (0.4, 2.0, 1.0), a: \"a\", b: \"b\"))),
                ]),
            ])"
        )
    };
    let said = |text: String| {
        write(root, "scenes/s.scene.ron", &text);
        let problems = check(root).problems;
        problems
            .into_iter()
            .map(|p| (p.level, p.message))
            .collect::<Vec<_>>()
    };
    for turn in [0.0, 30.0, 45.0] {
        // The boxes meet: nothing to say.
        assert_eq!(said(scene(turn, 4.0, 2.0)), []);
        // A wall of 0.3 m that neither box reaches into.
        let gap = said(scene(turn, 4.3, 2.15));
        let [(level, message)] = &gap[..] else {
            panic!("{turn}: {gap:?}");
        };
        assert_eq!(*level, Level::Error);
        assert!(
            message.contains("the rooms `house/a` and `house/b` do not meet")
                || message.contains("the rooms `a` and `b` do not meet"),
            "{message}"
        );
    }
    // A doorway that stops short of a room.
    let short = said(scene(0.0, 4.0, 2.5));
    assert!(
        short
            .iter()
            .any(|(l, m)| *l == Level::Error && m.contains("does not reach the room")),
        "{short:?}"
    );
}

/// A room's box reaches the outer face of its walls to the street (issue
/// #377): one that stops at the inner face is said, and the street's walls
/// inside a box that reaches out are not.
#[test]
fn a_room_that_stops_short_of_its_doorway_is_said() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        "assets/manifest.toml",
        "version = 1\n[models.wall]\nfile = \"wall.glb\"\n",
    );
    let at = |x: f32, z: f32| {
        format!(
            "transform: (pos: ({x:?}, 0.0, {z:?}), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0))"
        )
    };
    // The front wall is 1.9..2.25: the room's inner face, the shell's outer
    // one. `depth` is the room box's.
    let said = |depth: f32, turn: f32, lamp_z: f32| {
        let (front, door, lamp) = (at(1.5, 2.15), at(0.0, 2.075), at(0.0, lamp_z));
        let text = format!(
            "(version: 18, name: \"s\", entities: [
                (name: \"street\", transform: (pos: (0.0, 40.0, 0.0), rot: (0.0, 0.0, 0.0),
                    scale: (1.0, 1.0, 1.0)), vis: Some(Cell(size: (1.0, 1.0, 1.0), exterior: true))),
                (name: \"house\", transform: (pos: (3.0, 0.0, 1.0), rot: (0.0, {turn:?}, 0.0),
                    scale: (1.0, 1.0, 1.0)), children: [
                    (name: \"a\", vis: Some(Cell(size: (4.0, 3.0, {depth:?})))),
                    (name: \"front\", {front}, model: Some((path: \"models/wall\"))),
                    (name: \"lamp\", {lamp}, model: Some((path: \"models/wall\"))),
                    (name: \"door\", {door},
                        vis: Some(Portal(size: (1.2, 2.0, 0.35), a: \"a\", b: \"street\"))),
                ]),
            ])"
        );
        write(root, "scenes/s.scene.ron", &text);
        let problems = check(root).problems;
        problems
            .into_iter()
            .map(|p| (p.level, p.message))
            .collect::<Vec<_>>()
    };
    for turn in [0.0, 30.0] {
        // Out to the outer face: nothing to say, the shell wall included.
        assert_eq!(said(4.5, turn, 8.0), [], "{turn}");
        // At the inner face.
        let short = said(3.8, turn, 8.0);
        let [(level, message)] = &short[..] else {
            panic!("{turn}: {short:?}");
        };
        assert_eq!(*level, Level::Warning);
        assert!(
            message.contains("stops 0.35 m short of the doorway's outer face"),
            "{message}"
        );
        // A street model well inside the room is still said.
        let inside = said(4.5, turn, 0.5);
        assert!(
            matches!(&inside[..], [(Level::Warning, m)] if m.contains("but the street's")),
            "{turn}: {inside:?}"
        );
    }
}

/// A `keep_off` name that nothing in the scene answers to keeps plants off
/// nothing (#374): `scene check` warns.
#[test]
fn a_keep_off_name_that_matches_nothing_is_warned_of() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        "assets/foliage/lawn.foliage.ron",
        r#"(species: [(model: "models/tuft", per_m2: 1.0)], keep_off: ["wall", "road"])"#,
    );
    write(
        root,
        "scenes/yard.scene.ron",
        r#"(version: 18, name: "yard", entities: [
            (name: "kerb", tags: ["road"]),
            (name: "lawn", foliage: Some((rules: "foliage/lawn", area: Box((4.0, 2.0, 4.0))))),
        ])"#,
    );
    let r = check(root);
    let said: Vec<_> = r
        .problems
        .iter()
        .filter(|p| p.message.contains("keep_off"))
        .collect();
    assert!(
        said.len() == 1
            && said[0].level == Level::Warning
            && said[0].entity == Some(vec![1])
            && said[0].message.contains("`wall`"),
        "{:#?}",
        r.problems
    );
}

/// A skinned model with `relief_edges` writes no `RLFW` march weights (ADR 0124
/// §6), so drawing it under a material with `parallax` tears its edges and
/// `scene check` warns; unskinned relieved models or materials without
/// `parallax` do not warn.
#[test]
fn a_skinned_relieved_model_under_parallax_is_warned_of() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let skin_dir = root.join("assets/shared/sprites");
    std::fs::create_dir_all(&skin_dir).unwrap();
    {
        let f = std::fs::File::create(skin_dir.join("h.png")).unwrap();
        let mut e = png::Encoder::new(f, 2, 2);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header()
            .unwrap()
            .write_image_data(&[200u8; 16])
            .unwrap();
    }
    // A minimal two-node glTF box with a skin (one joint) and UVs, plus the
    // same box without a skin.
    let mut bin = Vec::new();
    let faces: [([f32; 3], [[f32; 3]; 4]); 6] = [
        (
            [0.0, 0.0, 1.0],
            [
                [-0.5, 0.0, 0.5],
                [0.5, 0.0, 0.5],
                [0.5, 1.0, 0.5],
                [-0.5, 1.0, 0.5],
            ],
        ),
        (
            [0.0, 0.0, -1.0],
            [
                [0.5, 0.0, -0.5],
                [-0.5, 0.0, -0.5],
                [-0.5, 1.0, -0.5],
                [0.5, 1.0, -0.5],
            ],
        ),
        (
            [1.0, 0.0, 0.0],
            [
                [0.5, 0.0, 0.5],
                [0.5, 0.0, -0.5],
                [0.5, 1.0, -0.5],
                [0.5, 1.0, 0.5],
            ],
        ),
        (
            [-1.0, 0.0, 0.0],
            [
                [-0.5, 0.0, -0.5],
                [-0.5, 0.0, 0.5],
                [-0.5, 1.0, 0.5],
                [-0.5, 1.0, -0.5],
            ],
        ),
        (
            [0.0, 1.0, 0.0],
            [
                [-0.5, 1.0, 0.5],
                [0.5, 1.0, 0.5],
                [0.5, 1.0, -0.5],
                [-0.5, 1.0, -0.5],
            ],
        ),
        (
            [0.0, -1.0, 0.0],
            [
                [-0.5, 0.0, -0.5],
                [0.5, 0.0, -0.5],
                [0.5, 0.0, 0.5],
                [-0.5, 0.0, 0.5],
            ],
        ),
    ];
    for (_, ps) in &faces {
        for p in ps {
            for v in p {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
    }
    let norm_off = bin.len();
    for (n, _) in &faces {
        for _ in 0..4 {
            for v in n {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
    }
    let uv_off = bin.len();
    for _ in 0..6 {
        for uv in [[0.0f32, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]] {
            for v in uv {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
    }
    let joints_off = bin.len();
    for _ in 0..24 {
        bin.extend_from_slice(&[0u16, 0, 0, 0].map(u16::to_le_bytes).concat());
    }
    let weights_off = bin.len();
    for _ in 0..24 {
        for v in [1.0f32, 0.0, 0.0, 0.0] {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    let idx_off = bin.len();
    for f in 0..6u16 {
        let b = f * 4;
        for i in [b, b + 1, b + 2, b, b + 2, b + 3] {
            bin.extend_from_slice(&i.to_le_bytes());
        }
    }
    let ibm_off = bin.len();
    let ibm: [f32; 16] = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    for v in ibm {
        bin.extend_from_slice(&v.to_le_bytes());
    }
    let models_dir = root.join("assets/shared/models");
    std::fs::create_dir_all(&models_dir).unwrap();
    std::fs::write(models_dir.join("box.bin"), &bin).unwrap();
    let gltf = |skinned: bool| {
        let skin_attr = if skinned {
            r#", "JOINTS_0": 3, "WEIGHTS_0": 4"#
        } else {
            ""
        };
        let skin_node = if skinned {
            r#"[{"name": "bone"}, {"name": "mesh", "mesh": 0, "skin": 0}], "skins": [{"joints": [0], "inverseBindMatrices": 6}]"#
        } else {
            r#"[{"name": "mesh", "mesh": 0}]"#
        };
        format!(
            r#"{{
  "asset": {{"version": "2.0"}},
  "buffers": [{{"uri": "box.bin", "byteLength": {total}}}],
  "bufferViews": [
    {{"buffer": 0, "byteOffset": 0, "byteLength": {norm_off}}},
    {{"buffer": 0, "byteOffset": {norm_off}, "byteLength": {norm_len}}},
    {{"buffer": 0, "byteOffset": {uv_off}, "byteLength": {uv_len}}},
    {{"buffer": 0, "byteOffset": {joints_off}, "byteLength": {joints_len}}},
    {{"buffer": 0, "byteOffset": {weights_off}, "byteLength": {weights_len}}},
    {{"buffer": 0, "byteOffset": {idx_off}, "byteLength": {idx_len}}},
    {{"buffer": 0, "byteOffset": {ibm_off}, "byteLength": 64}}
  ],
  "accessors": [
    {{"bufferView": 0, "componentType": 5126, "count": 24, "type": "VEC3", "min": [-0.5, 0.0, -0.5], "max": [0.5, 1.0, 0.5]}},
    {{"bufferView": 1, "componentType": 5126, "count": 24, "type": "VEC3"}},
    {{"bufferView": 2, "componentType": 5126, "count": 24, "type": "VEC2"}},
    {{"bufferView": 3, "componentType": 5123, "count": 24, "type": "VEC4"}},
    {{"bufferView": 4, "componentType": 5126, "count": 24, "type": "VEC4"}},
    {{"bufferView": 5, "componentType": 5123, "count": 36, "type": "SCALAR"}},
    {{"bufferView": 6, "componentType": 5126, "count": 1, "type": "MAT4"}}
  ],
  "meshes": [{{"primitives": [{{"attributes": {{"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2{skin_attr}}}, "indices": 5}}]}}],
  "nodes": {skin_node},
  "scenes": [{{"nodes": {root_nodes}}}],
  "scene": 0
}}"#,
            total = bin.len(),
            norm_len = uv_off - norm_off,
            uv_len = joints_off - uv_off,
            joints_len = weights_off - joints_off,
            weights_len = idx_off - weights_off,
            idx_len = ibm_off - idx_off,
            root_nodes = if skinned { "[0, 1]" } else { "[0]" },
        )
    };
    write(root, "assets/shared/models/rigged.gltf", &gltf(true));
    write(root, "assets/shared/models/still.gltf", &gltf(false));
    write(
        root,
        "trino.toml",
        "[project]\nname = \"p\"\ntitle = \"P\"\nplatforms = [\"pc\"]\n",
    );
    write(
        root,
        "assets/materials/stone.material.ron",
        r#"(version: 1, texture: Some("sprites/h"), maps: (height: "sprites/h", relief_mm: 40))"#,
    );
    write(
        root,
        "assets/materials/deep.material.ron",
        r#"(version: 1, texture: Some("sprites/h"), maps: (height: "sprites/h", relief_mm: 40), parallax: (depth_mm: 40))"#,
    );
    write(
        root,
        "assets/manifest.toml",
        "version = 1\n\
         [sprites.h]\nfile = \"sprites/h.png\"\nkind = \"height\"\n\
         [models.rigged]\nfile = \"models/rigged.gltf\"\ntexture = \"sprites/h\"\n\
         relief_edges = { material = \"materials/stone\", width = 0.15, divisions = 3 }\n\
         [models.rigged_plain]\nfile = \"models/rigged.gltf\"\ntexture = \"sprites/h\"\n\
         [models.still]\nfile = \"models/still.gltf\"\ntexture = \"sprites/h\"\n\
         relief_edges = { material = \"materials/stone\", width = 0.15, divisions = 3 }\n",
    );
    write(
        root,
        "scenes/s.scene.ron",
        r#"(version: 18, name: "s", entities: [
            (name: "bad", model: Some((path: "models/rigged", material: Some("materials/deep")))),
            (name: "no_parallax", model: Some((path: "models/rigged", material: Some("materials/stone")))),
            (name: "no_relief", model: Some((path: "models/rigged_plain", material: Some("materials/deep")))),
            (name: "unskinned", model: Some((path: "models/still", material: Some("materials/deep")))),
        ])"#,
    );
    let r = check(root);
    let tears: Vec<_> = r
        .problems
        .iter()
        .filter(|p| p.message.contains("march weights"))
        .collect();
    assert!(
        tears.len() == 1
            && tears[0].level == Level::Warning
            && tears[0].entity == Some(vec![0])
            && tears[0].message.starts_with("bad:")
            && tears[0].message.contains("models/rigged"),
        "{:#?}",
        r.problems
    );
}
