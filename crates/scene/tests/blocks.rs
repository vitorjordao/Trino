//! Several blocks of props on an entity, in order, each on or off (issue
//! #325, ADR 0097).

use trino_core::scene::{BakedScene, TSCN_BLOCKS_VERSION, TSCN_PROPS_VERSION, TscnView};
use trino_scene::prefab::PREFAB_VERSION;
use trino_scene::props::write_section;
use trino_scene::schema::PropsSchema;
use trino_scene::{
    BlockOverride, Entity, Library, Override, Prefab, PrefabInstance, PropField, PropValue,
    PropsComponent, SCENE_VERSION, Scene, authored, bake, codegen, resolve,
};

fn n(kind: &str, n: i32) -> PropsComponent {
    PropsComponent::new(kind).with("n", PropValue::I32(n))
}

fn off(mut p: PropsComponent) -> PropsComponent {
    p.enabled = false;
    p
}

/// Three blocks on `post`, two of one kind and one off; one on `gate`.
fn scene() -> Scene {
    let mut s = Scene::new("blocks");
    let mut post = Entity::new("post");
    post.set_blocks(vec![
        n("trigger", 1).with("opens", PropValue::Entity("gate".into())),
        off(n("sound", 2)),
        n("trigger", 3),
    ]);
    let mut gate = Entity::new("gate");
    gate.set_blocks(vec![n("door", 4)]);
    s.entities = vec![Entity::new("ground"), post, gate];
    s
}

fn tscn(s: &Scene, lib: &Library) -> &'static [u8] {
    let (blob, warnings) = bake::to_tscn(s, lib);
    assert_eq!(warnings, [""; 0]);
    Box::leak(blob.into_boxed_slice())
}

type Read = Vec<(String, i32, bool)>;

fn read(blob: &'static [u8], node: usize) -> Read {
    let baked = BakedScene::parse(blob).unwrap();
    baked.validate_props().unwrap();
    let all = |b: trino_core::Props| (b.kind().to_string(), b.get_i32("n").unwrap(), b.enabled());
    let own: Read = baked.blocks(node).map(all).collect();
    let view = TscnView::parse(blob).unwrap();
    assert_eq!(view.blocks(node).map(all).collect::<Read>(), own);
    own
}

fn want(list: &[(&str, i32, bool)]) -> Read {
    let own = |&(k, n, on): &(&str, i32, bool)| (k.to_string(), n, on);
    list.iter().map(own).collect()
}

#[test]
fn three_blocks_come_back_in_order_from_ron_the_bake_and_the_exported_code() {
    let (s, lib) = (scene(), Library::default());
    let text = s.to_ron();
    assert!(text.contains("version: 13"), "{text}");
    assert_eq!(
        text.matches("enabled").count(),
        1,
        "only what is off:\n{text}"
    );
    assert_eq!(Scene::from_ron(&text).unwrap().entities, s.entities);

    let blob = tscn(&s, &lib);
    assert_eq!(blob[4..6], TSCN_BLOCKS_VERSION.to_le_bytes());
    let three = want(&[
        ("trigger", 1, true),
        ("sound", 2, false),
        ("trigger", 3, true),
    ]);
    assert_eq!(read(blob, 0), []);
    assert_eq!(read(blob, 1), three);
    assert_eq!(read(blob, 2), want(&[("door", 4, true)]));
    let baked = BakedScene::parse(blob).unwrap();
    assert_eq!(baked.props(1).unwrap().get_ref("opens"), Some(2));
    assert_eq!(baked.block(1, "trigger", 1).unwrap().get_i32("n"), Some(3));
    assert!(baked.block(1, "trigger", 2).is_none());

    // The exported code has the bytes of the blob's section.
    let (code, warnings) = codegen::to_rust(&s, &lib);
    assert_eq!(warnings, [""; 0]);
    assert!(code.contains("kind \"sound\" (disabled): n: 2"), "{code}");
    let table = code.split("PROPS_BYTES: [u8; ").nth(1).unwrap();
    let table = table.split_once("] = [").unwrap().1;
    let table = table.split_once("];").unwrap().0;
    let bytes: Vec<u8> = table
        .split(',')
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .map(|b| u8::from_str_radix(&b[2..], 16).unwrap())
        .collect();
    assert_eq!(bytes, baked.props_section().bytes());
    assert_eq!(bytes, write_section(&resolve(&s, &lib, 0.0).props).unwrap());
}

/// One block is written and baked as before there could be several, however
/// it was put there.
#[test]
fn one_block_keeps_its_bytes_and_its_version() {
    let old = r#"(
    version: 11,
    name: "one",
    entities: [
        (name: "a", props: Some((kind: "door", fields: [(key: "n", value: I32(4))]))), // the door
    ],
)
"#;
    let s = Scene::from_ron(old).unwrap();
    assert_eq!(s.to_ron_over(old), old);
    assert!(s.to_ron().contains("version: 11"));
    assert!(!s.to_ron().contains("blocks") && !s.to_ron().contains("enabled"));
    let mut built = s.clone();
    built.entities[0].set_blocks(vec![n("door", 4)]);
    assert_eq!(built, s);
    let blob = tscn(&s, &Library::default());
    assert_eq!(blob[4..6], TSCN_PROPS_VERSION.to_le_bytes());
    // The only block switched off is something new, and says so.
    built.entities[0].props.as_mut().unwrap().enabled = false;
    let saved = built.to_ron_over(old);
    assert!(saved.contains("version: 13") && saved.contains("// the door"));
    assert_eq!(Scene::from_ron(&saved).unwrap().entities, built.entities);
    let blob = tscn(&built, &Library::default());
    assert_eq!(blob[4..6], TSCN_BLOCKS_VERSION.to_le_bytes());
    assert_eq!(read(blob, 0), want(&[("door", 4, false)]));
    // A file with both: `props` first.
    let both = old.replace("version: 11", "version: 13").replace(
        "))), //",
        ")), blocks: [(kind: \"b\"), (kind: \"door\")]), //",
    );
    let s = Scene::from_ron(&both).unwrap();
    let kinds: Vec<_> = s.entities[0].blocks().map(|b| b.kind.as_str()).collect();
    assert_eq!(kinds, ["door", "b", "door"]);
    assert_eq!(s.to_ron_over(&both), both);
    assert_eq!(s.entities[0].block("door", 1).unwrap().fields, []);
}

/// Every version from before loads, exact rotations (v12) too, and is written
/// as it was; one from after is refused.
#[test]
fn older_files_load_and_newer_ones_do_not() {
    for v in 2..=SCENE_VERSION {
        let text = format!(r#"(version: {v}, name: "n", entities: [(name: "a")])"#);
        let s = Scene::from_ron(&text).unwrap_or_else(|e| panic!("v{v}: {e}"));
        assert_eq!((s.version, s.entities.len()), (SCENE_VERSION, 1));
        assert!(s.to_ron().contains("version: 11"));
    }
    for v in 1..=PREFAB_VERSION {
        let text = format!(r#"(version: {v}, root: (name: "a"))"#);
        let p = Prefab::from_ron(&text).unwrap_or_else(|e| panic!("v{v}: {e}"));
        assert!(p.version == PREFAB_VERSION && p.to_ron().contains("version: 9"));
    }
    let next = format!(r#"(version: {}, name: "n")"#, SCENE_VERSION + 1);
    assert!(Scene::from_ron(&next).unwrap_err().contains("newer"));
    let next = format!(r#"(version: {}, root: (name: "a"))"#, PREFAB_VERSION + 1);
    assert!(Prefab::from_ron(&next).unwrap_err().contains("newer"));
}

/// The comment each block of the file is under or beside, `""` for none, and
/// the comments a save lost.
fn noted(file: &str, s: &Scene) -> (Vec<(i32, String)>, Vec<String>) {
    let saved = s.to_ron_over(file);
    assert_eq!(&Scene::from_ron(&saved).unwrap(), s, "{saved}");
    let note = |line: &str| line.split_once("// ").map_or("", |(_, c)| c).to_string();
    let value = |line: &str| {
        let n = line.split_once("I32(")?.1.split_once(')')?.0;
        n.parse::<i32>().ok()
    };
    let lines = saved.lines().filter_map(|l| Some((value(l)?, note(l))));
    (lines.collect(), trino_scene::lost_comments(file, &saved))
}

const NOTED: &str = r#"(
    version: 13,
    name: "f",
    entities: [
        (name: "a", blocks: [
            (kind: "x", fields: [(key: "n", value: I32(1))]), // cellar
            (kind: "x", fields: [(key: "n", value: I32(2))]), // attic
            (kind: "x", fields: [(key: "n", value: I32(3))]), // well
            (kind: "y", fields: [(key: "n", value: I32(4))]), // yard
        ]),
    ],
)
"#;

fn pairs(list: &[(i32, &str)]) -> Vec<(i32, String)> {
    list.iter().map(|(n, c)| (*n, c.to_string())).collect()
}

/// Reordering, removing and editing blocks saves over the file: the comments
/// of the blocks that stay, stay.
#[test]
fn an_edited_block_changes_its_own_lines() {
    let mut s = Scene::from_ron(NOTED).unwrap();
    assert_eq!(s.to_ron_over(NOTED), NOTED);
    s.entities[0].blocks[2].fields[0].value = PropValue::I32(9);
    assert_eq!(s.to_ron_over(NOTED), NOTED.replace("I32(3)", "I32(9)"));
    let mut s = Scene::from_ron(NOTED).unwrap();
    s.entities[0].blocks.swap(0, 3);
    let (notes, lost) = noted(NOTED, &s);
    let want = [(4, "yard"), (2, "attic"), (3, "well"), (1, "cellar")];
    assert_eq!((notes, lost), (pairs(&want), vec![]));
    s.entities[0].blocks.remove(1);
    s.entities[0].blocks[0].fields[0].value = PropValue::I32(40);
    let (notes, lost) = noted(NOTED, &s);
    assert_eq!(notes[0], (40, "yard".into()), "the only one of its kind");
    assert_eq!(notes[2], (1, "cellar".into()));
    assert!(lost.contains(&"// attic".to_string()), "{lost:?}");
}

/// Two edits between two saves, where a kind comes more than once: a comment
/// goes with its block, or is said to be lost. It is never beside another.
#[test]
fn a_comment_never_goes_to_another_block_of_the_kind() {
    let set = |s: &mut Scene, i: usize, n| {
        s.entities[0].blocks[i].fields[0].value = PropValue::I32(n);
    };
    let of = |change: &dyn Fn(&mut Scene)| {
        let mut s = Scene::from_ron(NOTED).unwrap();
        change(&mut s);
        noted(NOTED, &s)
    };
    // The first goes and the second changes: which of the two is left?
    let (notes, lost) = of(&|s| {
        s.entities[0].blocks.remove(0);
        set(s, 0, 20);
    });
    assert_eq!(notes, pairs(&[(20, ""), (3, "well"), (4, "yard")]));
    assert_eq!(lost, ["// cellar", "// attic"]);
    // Two change places, and both are switched off.
    let (notes, lost) = of(&|s| {
        s.entities[0].blocks.swap(0, 1);
        s.entities[0].blocks[0].enabled = false;
        s.entities[0].blocks[1].enabled = false;
    });
    let want = [(2, "attic"), (1, "cellar"), (3, "well"), (4, "yard")];
    assert_eq!((notes, lost), (pairs(&want), vec![]));
    // Two change places, and both change.
    let (notes, lost) = of(&|s| {
        set(s, 0, 20);
        set(s, 1, 10);
    });
    assert_eq!(notes[..2], pairs(&[(20, ""), (10, "")]));
    assert_eq!(lost.len(), 2);
    // One goes, and a new one comes at the end.
    let (notes, _) = of(&|s| {
        s.entities[0].blocks.remove(1);
        s.entities[0].blocks.push(n("x", 5));
    });
    let want = [(1, "cellar"), (3, "well"), (4, "yard"), (5, "")];
    assert_eq!(notes, pairs(&want));
    // Two blocks that say the same thing.
    let twins = NOTED.replace("I32(2)", "I32(1)");
    let mut s = Scene::from_ron(&twins).unwrap();
    s.entities[0].blocks[0].enabled = false;
    s.entities[0].blocks[1].enabled = false;
    s.entities[0].blocks.swap(0, 2);
    let (notes, _) = noted(&twins, &s);
    assert_eq!(notes[..3], pairs(&[(3, "well"), (1, ""), (1, "")]));
}

/// An instance's changes say which block they are about, so each keeps its
/// own comment.
#[test]
fn the_comments_of_an_overrides_blocks_stay() {
    let file = r#"(
    version: 13,
    name: "f",
    entities: [
        (name: "a", prefab: Some((path: "prefabs/post", overrides: [(target: "bell", blocks: [
            (kind: "x", fields: [(key: "n", value: I32(1))]), // cellar
            (kind: "x", nth: 1, fields: [(key: "n", value: I32(2))]), // attic
        ])]))),
    ],
)
"#;
    let mut s = Scene::from_ron(file).unwrap();
    let inst = s.entities[0].prefab.as_mut().unwrap();
    let blocks = &mut inst.overrides[0].blocks;
    blocks.remove(0);
    blocks[0].fields[0].value = PropValue::I32(20);
    let (notes, lost) = noted(file, &s);
    assert_eq!(notes, pairs(&[(20, "attic")]));
    assert_eq!(lost, ["// cellar"]);
}

/// The block an entity had keeps its text and its comments when it gets a
/// second one, and when it is the only one again: `props` and `blocks` are
/// two fields of the file.
#[test]
fn a_second_block_leaves_the_text_of_the_first() {
    let file = r#"(
    version: 11,
    name: "f",
    entities: [
        (
            name: "a", // the entity
            // What opens it.
            props: Some((
                kind: "door",
                fields: [
                    // Not 5: it hits the lamp.
                    (key: "n", value: I32(4)), /* turns */
                    (key: "say", value: Text("two
                lines")),
                ],
            )), // the door
            tags: ["t"],
        ),
        (name: "b", props: Some((kind: "door", fields: [(key: "n", value: I32(6))])), tags: ["u"]), // b
    ],
)
"#;
    let two = r#"(
    version: 13,
    name: "f",
    entities: [
        (
            name: "a", // the entity
            // What opens it.
            blocks: [
                (
                    kind: "door",
                    fields: [
                        // Not 5: it hits the lamp.
                        (key: "n", value: I32(4)), /* turns */
                        (key: "say", value: Text("two
                lines")),
                    ],
                ), // the door
                (
                    kind: "bell",
                ),
            ],
            tags: ["t"],
        ),
        (name: "b", blocks: [
            (kind: "door", fields: [(key: "n", value: I32(6))]),
            (
                kind: "bell",
            ),
        ], tags: ["u"]), // b
    ],
)
"#;
    for eol in ["\n", "\r\n"] {
        let (file, two) = (file.replace('\n', eol), two.replace('\n', eol));
        let mut s = Scene::from_ron(&file).unwrap();
        let one = s.clone();
        for e in &mut s.entities {
            let first = e.props.clone().unwrap();
            e.set_blocks(vec![first, PropsComponent::new("bell")]);
        }
        assert_eq!(s.to_ron_over(&file), two);
        assert_eq!(Scene::from_ron(&two).unwrap(), s);
        // Back: the same text, but for the one that was on a line of its own.
        let back = one.to_ron_over(&two);
        assert_eq!(Scene::from_ron(&back).unwrap(), one);
        assert_eq!(back, file);
        // With a change in the block that stays, and the other one first.
        s.entities[0].blocks.swap(0, 1);
        let door = s.entities[0].blocks[1].fields.iter_mut();
        door.for_each(|f| {
            if f.key == "n" {
                f.value = PropValue::I32(3)
            }
        });
        let saved = s.to_ron_over(&file);
        assert_eq!(Scene::from_ron(&saved).unwrap(), s);
        assert_eq!(trino_scene::lost_comments(&file, &saved), [""; 0]);
        assert!(saved.contains("I32(3)), /* turns */"), "{saved}");
        // One left of two of a kind, with what is written around it.
        let around = NOTED.replace(
            "        (name: \"a\", blocks: [",
            "        (name: \"a\", blocks: [ // all",
        );
        let around = around.replace('\n', eol);
        let mut s = Scene::from_ron(&around).unwrap();
        let only = s.entities[0].blocks[1].clone();
        s.entities[0].set_blocks(vec![only]);
        let saved = s.to_ron_over(&around);
        assert_eq!(Scene::from_ron(&saved).unwrap(), s, "{saved}");
        assert!(saved.contains("I32(2))]) // attic"), "{saved}");
        assert_eq!(trino_scene::lost_comments(&around, &saved).len(), 3);
        // In a prefab's file too.
        let prefab = format!(
            "(version: 9, root: (name: \"r\", props: Some((kind: \"door\")), /* it */)){eol}"
        );
        let mut p = Prefab::from_ron(&prefab).unwrap();
        let first = p.root.props.clone().unwrap();
        p.root.set_blocks(vec![first, n("bell", 1)]);
        let saved = p.to_ron_over(&prefab);
        assert_eq!(Prefab::from_ron(&saved).unwrap(), p);
        assert!(saved.contains("(kind: \"door\"), /* it */"), "{saved}");
    }
}

/// A library with the prefab `prefabs/post`: a part `bell` with four blocks,
/// two of the kind `trigger`.
fn library() -> Library {
    let mut root = Entity::new("post");
    let mut bell = Entity::new("bell");
    bell.set_blocks(vec![
        n("trigger", 1),
        n("sound", 2),
        n("trigger", 3).with("to", PropValue::Entity("./bell".into())),
        off(n("sound", 4)),
    ]);
    root.children.push(bell);
    let mut lib = Library::default();
    let prefab = Prefab::new(root);
    // Through its file.
    let text = prefab.to_ron();
    assert!(text.contains("version: 11"), "{text}");
    let prefab = Prefab::from_ron(&text).unwrap();
    lib.prefabs.insert("prefabs/post".into(), prefab);
    lib
}

fn instance(overrides: Vec<Override>) -> Scene {
    let mut s = Scene::new("i");
    let mut e = Entity::new("p");
    e.prefab = Some(PrefabInstance {
        path: "prefabs/post".into(),
        overrides,
    });
    s.entities.push(e);
    s
}

fn block(kind: &str, nth: usize, enabled: Option<bool>, fields: Vec<PropField>) -> BlockOverride {
    BlockOverride {
        kind: kind.into(),
        nth,
        enabled,
        fields,
    }
}

fn on_bell(blocks: Vec<BlockOverride>) -> Override {
    Override {
        target: "bell".into(),
        blocks,
        ..Override::default()
    }
}

#[test]
fn an_instance_changes_one_field_of_the_second_block_of_a_kind() {
    let lib = library();
    let field = |v| vec![PropField::new("n", PropValue::I32(v))];
    let s = instance(vec![on_bell(vec![
        block("trigger", 1, None, field(30)),
        block("sound", 0, Some(false), Vec::new()),
        block("sound", 1, Some(true), Vec::new()),
    ])]);
    // Saved, read again, saved over itself.
    let text = s.to_ron();
    assert!(text.contains("version: 13"), "{text}");
    let s = Scene::from_ron(&text).unwrap();
    assert_eq!(s.to_ron_over(&text), text);
    let changed = [
        ("trigger", 1, true),
        ("sound", 2, false),
        ("trigger", 30, true),
        ("sound", 4, true),
    ];
    let blob = tscn(&s, &lib);
    assert_eq!(read(blob, 2), want(&changed));
    let bell = BakedScene::parse(blob).unwrap().block(2, "trigger", 1);
    assert_eq!(
        bell.unwrap().get_ref("to"),
        Some(2),
        "the rest is the prefab's"
    );
    // `props` is the first block's, as it was with one.
    let mut o = on_bell(Vec::new());
    o.props = field(10);
    let blob = tscn(&instance(vec![o]), &lib);
    assert_eq!(read(blob, 2)[0].1, 10);
    assert_eq!(read(blob, 2)[2].1, 3);
}

#[test]
fn an_override_of_a_block_that_is_not_there_is_said() {
    let lib = library();
    let v = |key: &str, v| vec![PropField::new(key, v)];
    let s = instance(vec![on_bell(vec![
        block("trigger", 2, Some(false), Vec::new()),
        block("trigger", 1, None, v("m", PropValue::I32(1))),
        block("sound", 0, None, v("n", PropValue::F32(1.0))),
        block("sound", 0, Some(false), Vec::new()),
    ])]);
    let said = resolve(&s, &lib, 0.0).warnings.join("\n");
    for what in [
        "changes its block `trigger #3`, which the prefab does not have",
        "sets the prop `m` of its block `trigger #2`, which the prefab does not have",
        "sets the prop `n` of its block `sound` as f32, but it is i32 in the prefab",
        "changes its block `sound` twice",
    ] {
        assert!(said.contains(what), "{what}:\n{said}");
        let all = authored(&s, &lib).problems.join("\n");
        assert!(
            all.contains(what),
            "a project's own bake too: {what}:\n{all}"
        );
    }
}

/// "Apply overrides to prefab" says what it could not give the prefab.
#[test]
fn applying_an_override_of_a_block_that_is_gone_says_so() {
    let mut lib = library();
    let mut root = on_bell(Vec::new());
    root.target = String::new();
    root.props = vec![PropField::new("n", PropValue::I32(1))];
    let mut s = instance(vec![
        on_bell(vec![
            block("trigger", 2, Some(false), Vec::new()),
            block("sound", 0, Some(false), Vec::new()),
            block("horn", 0, Some(false), Vec::new()),
        ]),
        root,
    ]);
    let given = lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
    let says = |what: &str| given.unfit.iter().filter(|u| u.contains(what)).count();
    assert_eq!(says("`bell` changes its block `trigger #3`, which"), 1);
    assert_eq!(says("`bell` changes its block `horn`, which"), 1);
    assert_eq!(says("`` sets props, but it has none"), 1);
    assert_eq!((given.unfit.len(), given.stale.len()), (3, 0), "{given:#?}");
    let bell = &given.content.root.children[0];
    assert!(
        !bell.block("sound", 0).unwrap().enabled,
        "the rest is there"
    );
}

/// `props` of an override is the first block, whichever it is: said when the
/// part has several, hidden instances too.
#[test]
fn an_override_that_names_no_block_is_said_when_there_are_several() {
    use trino_scene::prefab::first_block_overrides;
    let mut lib = library();
    let mut o = on_bell(Vec::new());
    o.props = vec![PropField::new("n", PropValue::I32(10))];
    let mut inner = instance(vec![o.clone()]).entities.remove(0);
    inner.visible = false;
    let mut top = Entity::new("top");
    top.children.push(inner);
    let mut said = Vec::new();
    first_block_overrides(&top, "", &lib.prefabs, &mut said);
    assert_eq!(said.len(), 1);
    assert!(said[0].starts_with("top/p: the `props` of the override of `bell`"));
    assert!(said[0].contains("first of its 4 blocks") && said[0].contains(r#"kind: "trigger""#));
    // Named, or with one block, there is nothing to say.
    top.children[0].prefab.as_mut().unwrap().overrides[0] =
        on_bell(vec![block("trigger", 0, None, o.props.clone())]);
    first_block_overrides(&top, "", &lib.prefabs, &mut said);
    let bell = &mut lib.prefabs.get_mut("prefabs/post").unwrap().root.children[0];
    bell.set_blocks(vec![n("trigger", 1)]);
    top.children[0].prefab.as_mut().unwrap().overrides[0] = o;
    first_block_overrides(&top, "", &lib.prefabs, &mut said);
    assert_eq!(said.len(), 1);
}

/// Every rule of ADR 0053 and 0092 holds for each block, not only the first.
#[test]
fn each_block_is_checked_and_named() {
    let mut lib = library();
    let schema = r#"(version: 1, kinds: [
        (kind: "trigger", fields: [(key: "n", default: I32(0), max: 5.0), (key: "to", default: Entity(""))]),
        (kind: "sound", fields: [(key: "n", default: I32(0))]),
    ])"#;
    let bad = |schema: Option<PropsSchema>, lib: &mut Library| {
        lib.props_schema = schema;
        let mut s = instance(vec![on_bell(vec![block(
            "trigger",
            1,
            None,
            vec![PropField::new("n", PropValue::I32(6))],
        )])]);
        let mut e = Entity::new("e");
        e.set_blocks(vec![
            n("trigger", 1),
            PropsComponent::new("trigger")
                .with("to", PropValue::Entity("nowhere".into()))
                .with("n", PropValue::F32(f32::NAN)),
            n("trigger", 7).with("n", PropValue::I32(1)),
            n("", 1),
        ]);
        s.entities.push(e);
        let mut said = resolve(&s, lib, 0.0).warnings;
        let mut tree = Vec::new();
        if let Some(schema) = &lib.props_schema {
            for e in &s.entities {
                schema.check_tree(e, "", &lib.prefabs, &mut tree);
            }
            assert!(
                tree.iter().all(|t| said.contains(t)),
                "{tree:#?}\n{said:#?}"
            );
        }
        said.sort();
        (said.join("\n"), tree.join("\n"))
    };
    let (said, _) = bad(None, &mut lib);
    for what in [
        "e [trigger #2]: props `to` refers to `nowhere`, which is not in the scene",
        "e [trigger #2]: props `n` is not a finite number",
        "e [trigger #2]: props `n` is f32, but",
        "e [trigger #3]: props has the key `n` twice",
        "e []: props need a kind",
    ] {
        assert!(said.contains(what), "{what}:\n{said}");
    }
    // (The walk that sees hidden entities too says the same.)
    let (said, tree) = bad(Some(PropsSchema::from_ron(schema).unwrap()), &mut lib);
    for what in [
        "e [trigger #2]: props `n` is f32, but the schema has it as i32",
        "e [trigger #3]: props `n` is 7, out of the schema's range (at most 5)",
        "p/post/bell [trigger #2]: props `n` is 6, out of the schema's range (at most 5)",
    ] {
        assert!(said.contains(what), "{what}:\n{said}");
        assert!(tree.contains(what), "{what}:\n{tree}");
    }
    // A path from the scene root in the second block of a prefab's part.
    let mut root = Entity::new("r");
    root.set_blocks(vec![
        n("a", 1),
        PropsComponent::new("b").with("to", PropValue::Entity("x/r".into())),
    ]);
    assert_eq!(Prefab::new(root).absolute_refs().len(), 1);
}

/// A project's own bake reads every block of every entity, hidden ones too,
/// and what each reference names.
#[test]
fn the_authored_scene_has_every_block_and_target() {
    let lib = library();
    let mut s = instance(Vec::new());
    s.entities[0].visible = false;
    let mut e = Entity::new("e");
    e.set_blocks(vec![n("a", 1), off(n("b", 2))]);
    s.entities.push(e);
    let all = authored(&s, &lib);
    assert_eq!(all.problems, [""; 0]);
    let find = |name: &str| all.entities.iter().position(|e| e.name == name).unwrap();
    let bell = find("p/post/bell");
    assert!(!all.entities[bell].shown);
    let to = all.entities[bell].entity.block("trigger", 1).unwrap();
    let Some(PropValue::Entity(to)) = to.get("to") else {
        panic!()
    };
    assert_eq!(all.target(bell, to), Ok(Some(bell)));
    assert_eq!(all.target(bell, "."), Ok(Some(find("p/post"))));
    assert_eq!(all.target(bell, "e"), Ok(Some(find("e"))));
    assert_eq!(all.target(bell, ""), Ok(None));
    assert!(all.target(find("e"), "./bell").is_err(), "not in a prefab");
    assert!(all.target(bell, "nope").is_err());
    let on: Vec<bool> = all.entities[find("e")]
        .entity
        .blocks()
        .map(|b| b.enabled)
        .collect();
    assert_eq!(on, [true, false]);
}

/// The bytes of a v17 scene do not change, and the fuzz corpus starts from
/// them (`TRINO_WRITE_SEED=<dir> cargo test -p trino-scene --test blocks`
/// writes them again): `fuzz/seeds/tscn/blocks_v17`.
#[test]
fn the_fuzz_seed_is_this_scene() {
    let blob = tscn(&scene(), &Library::default());
    if let Ok(dir) = std::env::var("TRINO_WRITE_SEED") {
        std::fs::write(std::path::Path::new(&dir).join("blocks_v17"), blob).unwrap();
        return;
    }
    let seed = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fuzz/seeds/tscn/blocks_v17"
    );
    assert!(std::fs::read(seed).unwrap() == blob, "write the seed again");
}
