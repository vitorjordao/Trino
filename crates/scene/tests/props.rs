//! Typed game data on scene entities (issue #174, ADR 0053): `props` in the
//! scene and prefab files, references resolved to node indices at the bake,
//! the TSCN's props section and the exported Rust table carrying the same
//! bytes, and the `scene check` errors that name the entity.

use trino_core::{BakedScene, Color, PropsSection, Vec2, Vec3, asset_id};
use trino_scene::{
    ColliderComponent, Entity, Library, ModelComponent, Override, Prefab, PrefabInstance,
    PropField, PropValue, PropsComponent, Scene, SpriteComponent, Target, Variant, bake, codegen,
    props, resolve, resolve_for,
};

fn leak(v: Vec<u8>) -> &'static [u8] {
    Box::leak(v.into_boxed_slice())
}

fn patrol(speed: f32, end: &str) -> PropsComponent {
    PropsComponent::new("patrol")
        .with("speed", PropValue::F32(speed))
        .with("end", PropValue::Entity(end.into()))
        .with("loop", PropValue::Bool(true))
}

/// A lamp prefab: a root with a bulb part whose props point at the root's
/// other part by a relative path.
fn library() -> Library {
    let mut lib = Library::default();
    let mut root = Entity::new("lamp");
    root.children.push(Entity::new("post"));
    let mut bulb = Entity::new("bulb").with_model(ModelComponent::new("models/bulb"));
    bulb.props = Some(
        PropsComponent::new("flicker")
            .with("rate", PropValue::F32(4.0))
            .with("base", PropValue::Entity("./post".into()))
            .with("self", PropValue::Entity(".".into())),
    );
    root.children.push(bulb);
    lib.prefabs.insert("prefabs/lamp".into(), Prefab::new(root));
    lib
}

/// Names, a marker the patrol points at, a prefab instance and a node
/// without props between them: the props' nodes are not 0, 1, 2.
fn scene() -> Scene {
    let mut s = Scene::new("props");
    s.entities
        .push(Entity::new("ground").with_model(ModelComponent::new("models/ground")));
    let mut walker = Entity::new("walker").with_model(ModelComponent::new("models/robot"));
    walker.props = Some(
        patrol(1.5, "gameplay/end")
            .with("lamp", PropValue::Entity("lamp-1/lamp/bulb".into()))
            .with("home", PropValue::Vec3([1.0, 2.0, 3.0]))
            .with("tint", PropValue::Color([9, 8, 7, 255]))
            .with("model", PropValue::Asset("models/robot".into()))
            .with("name", PropValue::Text("north gate".into()))
            .with("stops", PropValue::Vec2s(vec![[0.0, 1.0], [2.0, 3.0]]))
            .with(
                "gates",
                PropValue::Entities(vec!["gameplay/end".into(), String::new()]),
            ),
    );
    s.entities.push(walker);
    let mut lamp = Entity::new("lamp-1").at([4.0, 0.0, 0.0]);
    lamp.prefab = Some(PrefabInstance::new("prefabs/lamp"));
    s.entities.push(lamp);
    let mut gameplay = Entity::new("gameplay");
    gameplay
        .children
        .push(Entity::new("end").at([0.0, 0.0, 9.0]));
    s.entities.push(gameplay);
    s
}

#[test]
fn props_round_trip_through_ron_and_older_files_load() {
    let s = scene();
    let text = s.to_ron();
    assert!(text.contains("props: Some("), "{text}");
    assert!(text.contains("F32(1.5)") && text.contains("Entity(\"gameplay/end\")"));
    assert_eq!(Scene::from_ron(&text).unwrap(), s);
    // A scene without props writes none: the file is what it was.
    let plain = Scene::new("plain").to_ron();
    assert!(!plain.contains("props"));
    // v8 (before props) loads as the current version, with none.
    let v8 = r#"(version: 8, name: "old", entities: [(name: "a")])"#;
    let old = Scene::from_ron(v8).unwrap();
    assert_eq!(old.version, trino_scene::SCENE_VERSION);
    assert!(old.entities[0].props.is_none());
    // A hand-written scene with the fields in the issue's order.
    let hand = r#"(version: 9, name: "h", entities: [(name: "a", props: Some((
        kind: "door",
        fields: [(key: "locked", value: Bool(true)), (key: "keys", value: I32s([1, 2]))],
    )))])"#;
    let h = Scene::from_ron(hand).unwrap();
    let p = h.entities[0].props.as_ref().unwrap();
    assert_eq!(p.kind, "door");
    assert_eq!(p.get("keys"), Some(&PropValue::I32s(vec![1, 2])));
    // A misspelt field is refused, never silently dropped by the next save.
    for bad in [
        r#"(version: 9, name: "h", entities: [(name: "a", props: Some((kind: "x", feilds: [])))])"#,
        r#"(version: 9, name: "h", entities: [(name: "a", props: Some((kind: "x",
            fields: [(key: "k", value: I32(1), unit: "m")])))])"#,
    ] {
        assert!(Scene::from_ron(bad).is_err(), "{bad}");
    }
    // Prefabs carry them (v7); a v6 prefab loads.
    let (lib, mut pf) = (library(), String::new());
    pf.push_str(&lib.prefabs["prefabs/lamp"].to_ron());
    assert!(pf.contains("version: 9") && pf.contains("flicker"), "{pf}");
    assert_eq!(
        Prefab::from_ron(&pf).unwrap(),
        lib.prefabs["prefabs/lamp"].clone()
    );
    let v6 = r#"(version: 6, root: (name: "x"))"#;
    assert!(Prefab::from_ron(v6).unwrap().root.props.is_none());
}

#[test]
fn references_resolve_to_node_indices_and_the_blob_reads_them() {
    let (s, lib) = (scene(), library());
    let r = resolve(&s, &lib, 0.0);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let names: Vec<&str> = r
        .items
        .iter()
        .filter(|i| i.exported())
        .map(|i| i.name.as_str())
        .collect();
    let at = |n: &str| names.iter().position(|x| *x == n).unwrap();
    assert_eq!(
        names,
        [
            "ground",
            "walker",
            "lamp-1",
            "lamp-1/lamp",
            "lamp-1/lamp/post",
            "lamp-1/lamp/bulb",
            "gameplay",
            "gameplay/end"
        ]
    );
    // Only the nodes with props, ascending by node.
    assert_eq!(
        r.props.iter().map(|p| p.node as usize).collect::<Vec<_>>(),
        [at("walker"), at("lamp-1/lamp/bulb")]
    );

    let (blob, warnings) = bake::to_tscn(&s, &lib);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(u16::from_le_bytes([blob[4], blob[5]]), 11, "a v11 blob");
    let baked = BakedScene::parse(leak(blob)).unwrap();
    // Parse validated every node and reference against the node count.
    let w = baked.props(at("walker")).unwrap();
    assert_eq!((w.kind(), w.get_f32("speed")), ("patrol", Some(1.5)));
    assert_eq!(w.get_bool("loop"), Some(true));
    assert_eq!(w.get_vec3("home"), Some(Vec3::new(1.0, 2.0, 3.0)));
    assert_eq!(w.get_color("tint"), Some(Color::rgba(9, 8, 7, 255)));
    assert_eq!(w.get_asset("model"), Some(asset_id("models/robot")));
    assert_eq!(w.get_str("name"), Some("north gate"));
    let stops = w.get_list("stops").unwrap();
    assert_eq!(stops.vec2(1), Some(Vec2::new(2.0, 3.0)));
    // The reference is the index of the node it names, and the blob's node
    // at that index is that entity.
    let end = w.get_ref("end").unwrap();
    assert_eq!(baked.node(end).name, "gameplay/end");
    let lamp = w.get_ref("lamp").unwrap();
    assert_eq!(baked.node(lamp).name, "lamp-1/lamp/bulb");
    let gates = w.get_list("gates").unwrap();
    assert_eq!((gates.entity(0), gates.entity(1)), (Some(end), None));
    // The prefab's own relative paths: `./post` and `.` per instance.
    let b = baked.props(lamp).unwrap();
    assert_eq!(b.kind(), "flicker");
    assert_eq!(
        baked.node(b.get_ref("base").unwrap()).name,
        "lamp-1/lamp/post"
    );
    assert_eq!(baked.node(b.get_ref("self").unwrap()).name, "lamp-1/lamp");
    assert!(baked.props(at("ground")).is_none());
}

#[test]
fn two_instances_of_a_prefab_each_point_at_their_own_parts() {
    let (mut s, lib) = (scene(), library());
    let mut second = Entity::new("lamp-2").at([8.0, 0.0, 0.0]);
    second.prefab = Some(PrefabInstance::new("prefabs/lamp"));
    s.entities.push(second);
    let (blob, warnings) = bake::to_tscn(&s, &lib);
    assert!(warnings.is_empty(), "{warnings:?}");
    let baked = BakedScene::parse(leak(blob)).unwrap();
    for lamp in ["lamp-1", "lamp-2"] {
        let bulb = baked.find(&format!("{lamp}/lamp/bulb")).unwrap();
        let i = baked.nodes().position(|n| n.name == bulb.name).unwrap();
        let base = baked.props(i).unwrap().get_ref("base").unwrap();
        assert_eq!(baked.node(base).name, format!("{lamp}/lamp/post"));
    }
}

#[test]
fn the_section_the_tscn_carries_is_the_one_codegen_writes() {
    let (s, lib) = (scene(), library());
    let r = resolve(&s, &lib, 0.0);
    let want = props::write_section(&r.props).unwrap();
    let (blob, _) = bake::to_tscn(&s, &lib);
    let baked = BakedScene::parse(leak(blob)).unwrap();
    assert_eq!(baked.props_section().bytes(), &want[..], "TSCN");
    // The exported code: its byte table, read back, is the same section.
    let (code, warnings) = codegen::to_rust(&s, &lib);
    assert!(warnings.is_empty(), "{warnings:?}");
    let table = code.split("pub static PROPS_BYTES").nth(1).unwrap();
    let len: usize = table
        .split("[u8; ")
        .nth(1)
        .unwrap()
        .split(']')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let body = table
        .split("= [")
        .nth(1)
        .unwrap()
        .split("];")
        .next()
        .unwrap();
    let bytes: Vec<u8> = body
        .split(',')
        .filter_map(|b| b.trim().strip_prefix("0x"))
        .map(|b| u8::from_str_radix(b, 16).unwrap())
        .collect();
    assert_eq!((bytes.len(), len), (want.len(), want.len()));
    assert_eq!(bytes, want, "codegen");
    assert!(code.contains(
        "pub static PROPS: PropsSection<'static> =\n    PropsSection::new(&PROPS_BYTES).for_nodes("
    ));
    // The comments name the node and what it says, for a human diff.
    assert!(code.contains("// node 1 \"walker\" kind \"patrol\": speed: 1.5, end: -> node 7"));
    // The generated tables validate against the generated nodes.
    let nodes = baked.node_count();
    PropsSection::parse_for(&bytes, nodes).unwrap();
}

#[test]
fn a_sprite_only_entity_with_props_is_a_node() {
    let mut s = Scene::new("hud");
    let mut label = Entity::new("label");
    label.sprite = Some(SpriteComponent::new("sprites/label"));
    label.props = Some(PropsComponent::new("text").with("id", PropValue::I32(3)));
    s.entities.push(label);
    s.entities.push(Entity::new("plain").at([1.0, 0.0, 0.0]));
    let mut sprite_only = Entity::new("icon");
    sprite_only.sprite = Some(SpriteComponent::new("sprites/icon"));
    s.entities.push(sprite_only);
    let (blob, _) = bake::to_tscn(&s, &Library::default());
    let baked = BakedScene::parse(leak(blob)).unwrap();
    assert_eq!(
        baked.node_count(),
        2,
        "the icon alone is left in the editor"
    );
    assert_eq!(baked.props(0).unwrap().get_i32("id"), Some(3));
}

/// The messages `scene check` prints for each mistake, each naming the
/// entity.
fn problems(s: &Scene, lib: &Library) -> Vec<String> {
    resolve(s, lib, 0.0).warnings
}

fn one(props: PropsComponent) -> Scene {
    let mut s = Scene::new("bad");
    let mut e = Entity::new("target");
    e.props = Some(props);
    s.entities.push(e);
    s.entities.push(Entity::new("other"));
    s
}

#[test]
fn a_broken_reference_is_an_error_that_names_the_entity() {
    let lib = Library::default();
    let w = problems(
        &one(PropsComponent::new("k").with("to", PropValue::Entity("nowhere".into()))),
        &lib,
    );
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].starts_with("target: props `to` refers to `nowhere`"),
        "{w:?}"
    );
    // A list names the same way; one bad element is enough.
    let w = problems(
        &one(PropsComponent::new("k").with(
            "all",
            PropValue::Entities(vec!["other".into(), "typo".into()]),
        )),
        &lib,
    );
    assert!(
        w.iter()
            .any(|m| m.contains("`all`") && m.contains("`typo`")),
        "{w:?}"
    );
    // Unset (`""`) and a real name are fine.
    let ok = problems(
        &one(PropsComponent::new("k")
            .with("to", PropValue::Entity("other".into()))
            .with("none", PropValue::Entity(String::new()))),
        &lib,
    );
    assert!(ok.is_empty(), "{ok:?}");
    // The check flags a reference to a sprite-only entity, one that is
    // ambiguous, and a relative one outside a prefab.
    let mut s = one(PropsComponent::new("k").with("to", PropValue::Entity("icon".into())));
    let mut icon = Entity::new("icon");
    icon.sprite = Some(SpriteComponent::new("sprites/icon"));
    s.entities.push(icon);
    let w = problems(&s, &lib);
    assert!(w.iter().any(|m| m.contains("not a scene node")), "{w:?}");
    let mut s = one(PropsComponent::new("k").with("to", PropValue::Entity("other".into())));
    s.entities.push(Entity::new("other"));
    let w = problems(&s, &lib);
    assert!(
        w.iter()
            .any(|m| m.starts_with("target:") && m.contains("2 entities")),
        "{w:?}"
    );
    let w = problems(
        &one(PropsComponent::new("k").with("to", PropValue::Entity("./x".into()))),
        &lib,
    );
    assert!(
        w.iter()
            .any(|m| m.starts_with("target:") && m.contains("not in one")),
        "{w:?}"
    );
}

#[test]
fn a_reference_to_an_entity_a_platform_leaves_out_is_broken_there_only() {
    let mut s = one(PropsComponent::new("k").with("to", PropValue::Entity("other".into())));
    s.entities[1].platforms.n64 = Some(Variant {
        disabled: true,
        ..Variant::default()
    });
    let lib = Library::default();
    assert!(resolve_for(&s, &lib, 0.0, Target::Pc).warnings.is_empty());
    let w = resolve_for(&s, &lib, 0.0, Target::N64).warnings;
    assert!(
        w.iter()
            .any(|m| m.starts_with("target:") && m.contains("`other`")),
        "{w:?}"
    );
    // The nodes' numbers differ per platform, and each bake says its own.
    let pc = bake::to_tscn_for(&s, &lib, Target::Pc).0;
    let pc = BakedScene::parse(leak(pc)).unwrap();
    assert_eq!(pc.props(0).unwrap().get_ref("to"), Some(1));
}

#[test]
fn a_duplicate_key_a_wrong_type_and_bad_values_are_errors() {
    let lib = Library::default();
    let w = problems(
        &one(PropsComponent::new("k")
            .with("speed", PropValue::F32(1.0))
            .with("speed", PropValue::F32(2.0))),
        &lib,
    );
    assert!(
        w.iter()
            .any(|m| m.starts_with("target:") && m.contains("`speed` twice")),
        "{w:?}"
    );
    // The same key of the same kind as another type on another entity.
    let mut s = Scene::new("types");
    for (name, v) in [
        ("fast", PropValue::F32(3.0)),
        ("slow", PropValue::I32(1)),
        ("lists", PropValue::F32s(vec![1.0])),
    ] {
        let mut e = Entity::new(name);
        e.props = Some(PropsComponent::new("patrol").with("speed", v));
        s.entities.push(e);
    }
    let mut other = Entity::new("door");
    other.props = Some(PropsComponent::new("door").with("speed", PropValue::Bool(true)));
    s.entities.push(other);
    let w = problems(&s, &lib);
    assert_eq!(w.len(), 2, "{w:?}");
    assert!(
        w[0].starts_with("slow: props `speed` is i32, but `fast` has it as f32 in kind `patrol`"),
        "{w:?}"
    );
    assert!(
        w[1].starts_with("lists: props `speed` is f32 list"),
        "{w:?}"
    );
    // Another kind may use the key as it likes.
    assert!(!w.iter().any(|m| m.starts_with("door:")));
    // No kind, no key, NaN, an empty asset.
    let w = problems(
        &one(PropsComponent {
            kind: String::new(),
            enabled: true,
            fields: vec![
                PropField::new("", PropValue::I32(1)),
                PropField::new("x", PropValue::F32(f32::NAN)),
                PropField::new("v", PropValue::Vec3([0.0, f32::INFINITY, 0.0])),
                PropField::new("a", PropValue::Asset(String::new())),
            ],
        }),
        &lib,
    );
    for what in [
        "need a kind",
        "empty key",
        "`x` is not a finite",
        "`v` is not a finite",
        "empty asset",
    ] {
        assert!(
            w.iter()
                .any(|m| m.starts_with("target:") && m.contains(what)),
            "{what}: {w:?}"
        );
    }
}

#[test]
fn a_prefab_instance_overrides_a_prop_with_the_same_type_only() {
    let lib = library();
    let mut s = Scene::new("o");
    let mut lamp = Entity::new("lamp-1");
    let mut inst = PrefabInstance::new("prefabs/lamp");
    inst.overrides.push(Override {
        target: "bulb".into(),
        props: vec![PropField::new("rate", PropValue::F32(9.0))],
        ..Override::default()
    });
    lamp.prefab = Some(inst.clone());
    s.entities.push(lamp);
    assert!(problems(&s, &lib).is_empty());
    let (blob, _) = bake::to_tscn(&s, &lib);
    let baked = BakedScene::parse(leak(blob)).unwrap();
    let i = baked
        .nodes()
        .position(|n| n.name == "lamp-1/lamp/bulb")
        .unwrap();
    assert_eq!(baked.props(i).unwrap().get_f32("rate"), Some(9.0));
    // The type changes, the key is new, the target has no props.
    for (target, field, what) in [
        (
            "bulb",
            PropField::new("rate", PropValue::I32(9)),
            "as i32, but it is f32",
        ),
        (
            "bulb",
            PropField::new("nope", PropValue::I32(1)),
            "does not have",
        ),
        (
            "post",
            PropField::new("rate", PropValue::F32(1.0)),
            "has none in the prefab",
        ),
    ] {
        let mut bad = s.clone();
        bad.entities[0].prefab.as_mut().unwrap().overrides = vec![Override {
            target: target.into(),
            props: vec![field],
            ..Override::default()
        }];
        let w = problems(&bad, &lib);
        assert!(
            w.iter()
                .any(|m| m.starts_with("lamp-1:") && m.contains(what)),
            "{what}: {w:?}"
        );
    }
    // The base value stays when the override is refused.
    let mut bad = s.clone();
    bad.entities[0].prefab.as_mut().unwrap().overrides[0].props =
        vec![PropField::new("rate", PropValue::I32(9))];
    let (blob, _) = bake::to_tscn(&bad, &lib);
    let baked = BakedScene::parse(leak(blob)).unwrap();
    assert_eq!(baked.props(i).unwrap().get_f32("rate"), Some(4.0));
}

#[test]
fn a_colliding_entity_keeps_its_props_and_assets_are_listed() {
    let mut s = Scene::new("a");
    let mut e = Entity::new("spawner").with_model(ModelComponent::new("models/box"));
    e.collider = Some(ColliderComponent::default());
    e.props = Some(
        PropsComponent::new("spawner")
            .with("what", PropValue::Asset("models/coin".into()))
            .with(
                "sounds",
                PropValue::Assets(vec!["sounds/pop".into(), "sounds/pop".into()]),
            ),
    );
    s.entities.push(e);
    assert_eq!(s.asset_refs(), ["models/box", "models/coin", "sounds/pop"]);
}

#[test]
fn the_writer_refuses_entries_out_of_order() {
    // Over-long keys are caught at authoring (`problems`), so the writer's
    // own limit is for what authoring would not catch: it refuses entries
    // out of order instead of writing a section no reader accepts.
    let n = |node| props::NodeProps {
        node,
        kind: "k".into(),
        enabled: true,
        fields: Vec::new(),
    };
    // (The same node again is its next block.)
    assert!(props::write_section(&[n(1), n(1)]).is_ok());
    assert!(props::write_section(&[n(2), n(1)]).is_err());
    assert!(props::write_section(&[n(1), n(2)]).is_ok());
    assert!(props::write_section(&[]).is_ok());
}

/// The validator refuses only what the writer never writes (ADR 0053 §7):
/// what the writer accepts parses, and what the validator refuses (empty,
/// long or repeated keys, an empty kind, NaN, too many fields) the writer
/// refuses too.
#[test]
fn what_the_writer_writes_the_validator_accepts_and_the_reverse() {
    let node = |node, kind: &str, fields: Vec<PropField<u32>>| props::NodeProps {
        node,
        kind: kind.into(),
        enabled: true,
        fields,
    };
    let f = |k: &str, v: PropValue<u32>| PropField {
        key: k.into(),
        value: v,
    };
    // Every type, lists between scalars, and the same text on two nodes
    // (one pool string for both).
    let good = vec![
        node(
            0,
            "a",
            vec![
                f("t", PropValue::Text("shared".into())),
                f("l", PropValue::F32s(vec![1.0, 2.0])),
                f("n", PropValue::I32(-1)),
                f("s", PropValue::Texts(vec!["shared".into(), "x".into()])),
                f("v", PropValue::Vec3s(vec![[1.0; 3]])),
                f("e", PropValue::Entities(vec![1, trino_core::NO_NODE])),
                f("c", PropValue::Color([1, 2, 3, 4])),
                f("as", PropValue::Asset("models/x".into())),
                f("b", PropValue::Bool(true)),
                f("v2", PropValue::Vec2([0.5, -0.5])),
            ],
        ),
        node(1, "b", vec![f("t", PropValue::Text("shared".into()))]),
    ];
    let bytes = props::write_section(&good).unwrap();
    PropsSection::parse_for(&bytes, 2).unwrap();
    let many: Vec<_> = (0..props::MAX_FIELDS)
        .map(|i| f(&format!("k{i}"), PropValue::I32(i as i32)))
        .collect();
    PropsSection::parse(&props::write_section(&[node(0, "m", many.clone())]).unwrap()).unwrap();
    let long = "k".repeat(props::MAX_NAME_BYTES + 1);
    let mut over = many;
    over.push(f("extra", PropValue::I32(0)));
    for bad in [
        node(0, "", vec![]),
        node(0, &long, vec![]),
        node(0, "x", vec![f("", PropValue::I32(1))]),
        node(0, "x", vec![f(&long, PropValue::I32(1))]),
        node(
            0,
            "x",
            vec![f("a", PropValue::I32(1)), f("a", PropValue::I32(2))],
        ),
        node(0, "x", vec![f("a", PropValue::F32(f32::NAN))]),
        node(
            0,
            "x",
            vec![f("a", PropValue::Vec2s(vec![[0.0, f32::INFINITY]]))],
        ),
        node(0, "x", over),
    ] {
        assert!(props::write_section(&[bad]).is_err());
    }
}

/// One rule for a reference that is an error, whatever stage finds it (ADR
/// 0053 §3): it reads as unset, element by element; the field keeps its type
/// and a list its length and its good elements.
#[test]
fn a_bad_reference_reads_as_unset_and_keeps_the_field_at_every_stage() {
    let lib = library();
    let mut s = one(PropsComponent::new("k")
        // Found nowhere (the link stage).
        .with("to", PropValue::Entity("nowhere".into()))
        // Relative outside a prefab (the visit stage).
        .with("rel", PropValue::Entity("./x".into()))
        // One bad element in a list of three.
        .with(
            "all",
            PropValue::Entities(vec!["other".into(), "typo".into(), "./y".into()]),
        )
        .with("ok", PropValue::I32(5)));
    s.entities.push(Entity::new("tail"));
    let r = resolve(&s, &lib, 0.0);
    assert!(!r.warnings.is_empty(), "every bad reference is an error");
    let p = &r.props[0];
    let keys: Vec<&str> = p.fields.iter().map(|f| f.key.as_str()).collect();
    assert_eq!(keys, ["to", "rel", "all", "ok"], "no field is dropped");
    let no = trino_core::NO_NODE;
    assert_eq!(p.fields[0].value, PropValue::Entity(no));
    assert_eq!(p.fields[1].value, PropValue::Entity(no));
    assert_eq!(p.fields[2].value, PropValue::Entities(vec![1, no, no]));
    // The bake carries the same: unset reads `None`, the list keeps its
    // length and its good element.
    let (blob, _) = bake::to_tscn(&s, &lib);
    let baked = BakedScene::parse(leak(blob)).unwrap();
    let b = baked.props(0).unwrap();
    assert_eq!((b.get_ref("to"), b.get_ref("rel")), (None, None));
    let all = b.get_list("all").unwrap();
    assert_eq!(
        (all.len(), all.entity(0), all.entity(1)),
        (3, Some(1), None)
    );
    assert_eq!(b.get_i32("ok"), Some(5));
}

/// A prefab names its own parts relative to its root: a path from the scene
/// root written in the prefab file would point every instance at the first
/// instance's part. It is refused, naming the prefab, the part and the key.
#[test]
fn an_absolute_path_inside_a_prefab_is_refused() {
    let mut lib = library();
    let mut root = lib.prefabs["prefabs/lamp"].root.clone();
    root.children[1].props = Some(
        PropsComponent::new("flicker")
            .with("rate", PropValue::F32(4.0))
            .with("base", PropValue::Entity("lamp-1/lamp/post".into()))
            .with("self", PropValue::Entity(".".into())),
    );
    lib.prefabs.insert("prefabs/lamp".into(), Prefab::new(root));
    let mut s = Scene::new("two");
    for (name, x) in [("lamp-1", 0.0), ("lamp-2", 4.0)] {
        let mut e = Entity::new(name).at([x, 0.0, 0.0]);
        e.prefab = Some(PrefabInstance::new("prefabs/lamp"));
        s.entities.push(e);
    }
    let w = problems(&s, &lib);
    let hits: Vec<&String> = w
        .iter()
        .filter(|m| m.starts_with("prefab `prefabs/lamp`:"))
        .collect();
    assert_eq!(hits.len(), 1, "once per prefab: {w:?}");
    assert!(
        hits[0].contains("`lamp/bulb`")
            && hits[0].contains("`base`")
            && hits[0].contains("`./post`"),
        "{w:?}"
    );
    // The same path written in the scene, on an instance's override, is
    // the scene's to write: no error.
    let mut lib = library();
    let mut root = lib.prefabs["prefabs/lamp"].root.clone();
    root.children[1].props =
        Some(PropsComponent::new("flicker").with("base", PropValue::Entity(String::new())));
    lib.prefabs.insert("prefabs/lamp".into(), Prefab::new(root));
    let mut over = s.clone();
    over.entities[1]
        .prefab
        .as_mut()
        .unwrap()
        .overrides
        .push(Override {
            target: "bulb".into(),
            props: vec![PropField::new(
                "base",
                PropValue::Entity("lamp-1/lamp/post".into()),
            )],
            ..Override::default()
        });
    assert!(
        problems(&over, &lib).is_empty(),
        "{:?}",
        problems(&over, &lib)
    );
}

/// The exported `PROPS` holds references to `NODES` like the baked reader:
/// it is built `for_nodes(NODES.len())`.
#[test]
fn the_exported_props_are_bounded_to_the_exported_nodes() {
    let (s, lib) = (scene(), library());
    let (code, _) = codegen::to_rust(&s, &lib);
    let (blob, _) = bake::to_tscn(&s, &lib);
    let nodes = BakedScene::parse(leak(blob)).unwrap().node_count();
    assert!(
        code.contains(&format!(
            "pub static PROPS: PropsSection<'static> =\n    PropsSection::new(&PROPS_BYTES).for_nodes({nodes});"
        )),
        "{}",
        code.split("pub static PROPS:").nth(1).unwrap_or("no PROPS")
    );
}

/// Every exported module has `PROPS`, so a game's `pub use
/// scene_n64::PROPS` compiles whichever variant a platform has: here the
/// only entity with props is left out on the N64.
#[test]
fn every_platforms_module_has_props_even_without_any() {
    let mut s = one(PropsComponent::new("k").with("n", PropValue::I32(1)));
    s.entities[0].platforms.n64 = Some(Variant {
        disabled: true,
        ..Variant::default()
    });
    let lib = Library::default();
    let pc = codegen::to_rust_for(&s, &lib, Target::Pc).0;
    assert!(pc.contains("pub static PROPS_BYTES"), "the PC has props");
    let n64 = codegen::to_rust_for(&s, &lib, Target::N64).0;
    assert!(
        n64.contains(
            "pub static PROPS: trino_core::PropsSection<'static> = trino_core::PropsSection::EMPTY;"
        ),
        "{n64}"
    );
    assert!(!n64.contains("PROPS_BYTES"));
    // A scene with no props at all has it too.
    let none = codegen::to_rust(&Scene::new("empty"), &lib).0;
    assert!(none.contains("pub static PROPS: trino_core::PropsSection<'static>"));
}
