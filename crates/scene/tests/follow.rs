//! References that follow a rename or a move (issue #357, ADR 0112).

use trino_scene::clip::Refs;
use trino_scene::follow::{Clash, Follow, Reshape, plan, still_names, still_names_part};
use trino_scene::schema::PropsSchema;
use trino_scene::{
    BlockRef, Entity, Library, Override, Prefab, PrefabInstance, PropField, PropValue,
    PropsComponent, Scene, Target, Variant, VisComponent, resolve,
};

const SCHEMA: &str = r#"(version: 1, kinds: [
    (kind: "gate", fields: [(key: "seconds", default: F32(1.0))]),
    (kind: "lever", fields: [
        (key: "one", default: Entity("")),
        (key: "list", default: Entities([])),
        (key: "block", default: Block((entity: "")), block: "gate"),
        (key: "blocks", default: Blocks([]), block: "gate"),
        (key: "inside", default: Struct([]), fields: [(key: "deep", default: Entity(""))]),
        (key: "stops", default: Structs([]), fields: [
            (key: "at", default: Block((entity: "")), block: "gate"),
        ]),
    ]),
])"#;

fn lib() -> Library {
    Library {
        props_schema: Some(PropsSchema::from_ron(SCHEMA).unwrap()),
        ..Default::default()
    }
}

fn field(key: &str, value: PropValue) -> PropField {
    let key = key.into();
    PropField { key, value }
}

fn block(kind: &str, fields: Vec<PropField>) -> PropsComponent {
    let mut p = PropsComponent::new(kind);
    p.fields = fields;
    p
}

fn to(name: &str) -> PropValue {
    PropValue::Entity(name.into())
}

fn with(name: &str, children: Vec<Entity>) -> Entity {
    let mut e = Entity::new(name);
    e.children = children;
    e
}

fn holding(name: &str, blocks: Vec<PropsComponent>) -> Entity {
    let mut e = Entity::new(name);
    e.set_blocks(blocks);
    e
}

/// A gate with the block a reference can point at.
fn gate(name: &str, children: Vec<Entity>) -> Entity {
    let mut e = holding(name, vec![block("gate", vec![])]);
    e.children = children;
    e
}

/// Every type of reference, each to `it` (a gate) and to `under` (one below).
fn of_each_type(it: &str, under: &str) -> PropsComponent {
    let at = |r: &str| BlockRef {
        entity: r.into(),
        nth: 0,
    };
    block(
        "lever",
        vec![
            field("one", to(it)),
            field(
                "list",
                PropValue::Entities(vec![under.into(), "guard".into(), it.into()]),
            ),
            field("block", PropValue::Block(at(under))),
            field("blocks", PropValue::Blocks(vec![at(it), at(under)])),
            field("inside", PropValue::Struct(vec![field("deep", to(under))])),
            field(
                "stops",
                PropValue::Structs(vec![
                    vec![field("at", PropValue::Block(at(it)))],
                    vec![field("at", PropValue::Block(at(under)))],
                ]),
            ),
        ],
    )
}

/// `of_each_type` as the list of its references.
const REFS_OF_EACH: [(bool, &str); 10] = [
    (false, "one"),
    (true, "list"),
    (false, "list: guard"),
    (false, "list"),
    (true, "block"),
    (false, "blocks"),
    (true, "blocks"),
    (true, "deep"),
    (false, "stops"),
    (true, "stops"),
];

/// What `of_each_type(it, under)` holds, in order.
fn expected(it: &str, under: &str) -> Vec<String> {
    REFS_OF_EACH
        .iter()
        .map(|&(below, what)| match what {
            "list: guard" => "guard".to_string(),
            _ if below => under.to_string(),
            _ => it.to_string(),
        })
        .collect()
}

/// `yard(gate(hinge), lever)`, `guard`, `shed`, `room-a`, `room-b`, `door`.
fn yard() -> Scene {
    let mut s = Scene::new("t");
    let lever = holding("lever", vec![of_each_type("yard/gate", "yard/gate/hinge")]);
    let gate = gate("gate", vec![gate("hinge", vec![])]);
    s.entities = vec![
        with("yard", vec![gate, lever]),
        Entity::new("guard"),
        Entity::new("shed"),
    ];
    s
}

fn refs(s: &Scene, path: &[usize]) -> Vec<String> {
    let blocks = s.get(path).unwrap().blocks();
    let fields = blocks.flat_map(|p| &p.fields);
    fields.flat_map(|f| f.value.refs()).cloned().collect()
}

fn warnings(s: &Scene, lib: &Library) -> Vec<String> {
    let r = resolve(s, lib, 0.0);
    let mut all = r.warnings.clone();
    all.extend(r.props_errors.iter().cloned());
    all
}

/// Rename in a scene, its references following.
fn rename(s: &mut Scene, lib: &Library, path: &[usize], name: &str) -> Result<Follow, Clash> {
    let follow = plan(s, Reshape::Rename { path, name }, Refs::Scene, lib)?;
    follow.apply(s);
    s.get_mut(path).unwrap().name = name.into();
    Ok(follow)
}

/// The same for a move.
fn move_to(
    s: &mut Scene,
    lib: &Library,
    paths: &[&[usize]],
    parent: Option<&[usize]>,
    at: usize,
) -> Result<Follow, Clash> {
    let paths: Vec<Vec<usize>> = paths.iter().map(|p| p.to_vec()).collect();
    let edit = Reshape::Move {
        paths: &paths,
        parent,
        at,
    };
    let follow = plan(s, edit, Refs::Scene, lib)?;
    follow.apply(s);
    s.move_to(&paths, parent, at).expect("a move");
    Ok(follow)
}

#[test]
fn every_type_of_reference_follows_a_rename_of_the_entity_and_of_its_parent() {
    let lib = lib();
    for (path, name, it, under) in [
        (&[0, 0][..], "hatch", "yard/hatch", "yard/hatch/hinge"),
        (&[0][..], "court", "court/gate", "court/gate/hinge"),
        (&[0, 0, 0][..], "pin", "yard/gate", "yard/gate/pin"),
    ] {
        let mut s = yard();
        assert_eq!(warnings(&s, &lib), [""; 0]);
        let follow = rename(&mut s, &lib, path, name).unwrap();
        let lever = [0, 1];
        assert_eq!(refs(&s, &lever), expected(it, under), "{name}");
        let changed = REFS_OF_EACH
            .iter()
            .filter(|(below, what)| !what.ends_with("guard") && (*below || it != "yard/gate"))
            .count();
        assert_eq!(follow.count(), changed, "{name}");
        assert_eq!(warnings(&s, &lib), [""; 0], "{name}");
    }
}

#[test]
fn every_type_of_reference_follows_a_move() {
    let lib = lib();
    for (moved, parent, lever, it) in [
        // The gate under the shed, the gate to the root, the yard under the
        // shed with the lever in it.
        (&[0, 0][..], Some(&[2][..]), &[0, 0][..], "shed/gate"),
        (&[0, 0][..], None, &[0, 0][..], "gate"),
        (&[0][..], Some(&[2][..]), &[1, 0, 1][..], "shed/yard/gate"),
    ] {
        let mut s = yard();
        let follow = move_to(&mut s, &lib, &[moved], parent, usize::MAX).unwrap();
        let under = format!("{it}/hinge");
        assert_eq!(refs(&s, lever), expected(it, &under), "{it}");
        assert_eq!(follow.count(), 9, "{it}");
        assert_eq!(follow.moved.len(), 1);
        assert_eq!(warnings(&s, &lib), [""; 0], "{it}");
    }
}

#[test]
fn grouping_and_ungrouping_are_moves_like_any_other() {
    let lib = lib();
    let mut s = yard();
    // A new empty, and what is grouped dragged into it.
    s.entities.push(Entity::new("group"));
    move_to(&mut s, &lib, &[&[0], &[1]], Some(&[3]), 0).unwrap();
    let lever = [1, 0, 1];
    assert_eq!(
        refs(&s, &lever),
        expected("group/yard/gate", "group/yard/gate/hinge")
            .iter()
            .map(|r| if r == "guard" { "group/guard" } else { r })
            .collect::<Vec<_>>()
    );
    assert_eq!(warnings(&s, &lib), [""; 0]);
    move_to(&mut s, &lib, &[&[1, 0], &[1, 1]], None, usize::MAX).unwrap();
    assert_eq!(refs(&s, &[2, 1]), expected("yard/gate", "yard/gate/hinge"));
    assert_eq!(warnings(&s, &lib), [""; 0]);
}

#[test]
fn an_edit_of_what_nothing_refers_to_changes_nothing() {
    let lib = lib();
    let mut s = yard();
    let before = s.clone();
    let follow = rename(&mut s, &lib, &[2], "barn").unwrap();
    assert_eq!(follow.count(), 0);
    let mut only_name = before.clone();
    only_name.entities[2].name = "barn".into();
    assert_eq!(s, only_name);
    // A reorder: every path is as it was.
    let follow = move_to(&mut s, &lib, &[&[0]], None, usize::MAX).unwrap();
    assert_eq!((follow.count(), follow.moved.len()), (0, 0));
}

#[test]
fn what_named_nothing_stays_as_it_was_written() {
    let lib = lib();
    let mut s = yard();
    let dangling = ["yard/nothing", "court/gate", "./gate", "."];
    s.entities[1].set_blocks(vec![block(
        "lever",
        vec![field(
            "list",
            PropValue::Entities(dangling.iter().map(|d| d.to_string()).collect()),
        )],
    )]);
    // The new path of the yard gives the second something to name.
    rename(&mut s, &lib, &[0], "court").unwrap();
    assert_eq!(refs(&s, &[1]), dangling);
}

#[test]
fn what_named_two_entities_stays_and_a_hidden_one_is_followed() {
    let lib = lib();
    let mut s = yard();
    s.entities.push(with("yard", vec![Entity::new("gate")]));
    s.entities[1].set_blocks(vec![block("lever", vec![field("one", to("yard/gate"))])]);
    // Two `yard/gate`: neither is meant.
    let follow = rename(&mut s, &lib, &[0], "court").unwrap();
    assert_eq!(refs(&s, &[1]), ["yard/gate"]);
    assert_eq!(follow.count(), 5, "the lever's to what only one `yard` has");

    // Of two, the visible one is meant; alone, a hidden one is too.
    let mut s = yard();
    s.entities[0].children[0].visible = false;
    rename(&mut s, &lib, &[0, 0], "hatch").unwrap();
    assert_eq!(refs(&s, &[0, 1])[0], "yard/hatch");

    // The one that is not visible goes and the reference stays with the other.
    let mut s = twins();
    rename(&mut s, &lib, &[0, 1], "spare").unwrap();
    assert_eq!(refs(&s, &[1]), ["yard/gate"]);
    rename(&mut s, &lib, &[0, 0], "hatch").unwrap();
    assert_eq!(refs(&s, &[1]), ["yard/hatch"]);
}

#[test]
fn an_edit_that_would_leave_a_reference_naming_two_is_refused() {
    let lib = lib();
    let mut s = yard();
    let before = s.clone();
    // To the name of a sibling: what names the gate would name the lever too.
    let two = rename(&mut s, &lib, &[0, 0], "lever");
    assert!(matches!(two, Err(Clash::Two { .. })), "{two:?}");
    assert_eq!(s, before);
    s.entities[0].children.push(Entity::new("hatch"));
    let two = rename(&mut s, &lib, &[0, 0], "hatch");
    // Which name, and who refers to it.
    let said = two.unwrap_err().to_string();
    assert!(
        said.contains("`yard/hatch`") && said.contains("`yard/lever`"),
        "{said}"
    );
    let mut s = before;
    // The other way: the name of what is referred to, given to another.
    let two = rename(&mut s, &lib, &[0, 1], "gate");
    assert!(matches!(two, Err(Clash::Two { .. })), "{two:?}");
    // And a move onto a namesake.
    s.entities[2].children.push(gate("gate", vec![]));
    let two = move_to(&mut s, &lib, &[&[2, 0]], Some(&[0]), 0);
    assert!(matches!(two, Err(Clash::Two { .. })), "{two:?}");
    let two = move_to(&mut s, &lib, &[&[0, 0]], Some(&[2]), 0);
    assert!(matches!(two, Err(Clash::Two { .. })), "{two:?}");
    // With nothing referring to either, two may have one name.
    s.entities.push(Entity::new("spare"));
    rename(&mut s, &lib, &[3], "shed").unwrap();
    // A name that leaves what is referred to with none is refused too.
    let mut s = yard();
    s.entities[1].set_blocks(vec![block("lever", vec![field("one", to("shed"))])]);
    let none = rename(&mut s, &lib, &[2], "");
    assert!(matches!(none, Err(Clash::Unnamed { .. })), "{none:?}");
}

/// `yard(gate, gate hidden)` and a lever that names `yard/gate`: the visible one.
fn twins() -> Scene {
    let mut shown = gate("gate", vec![]);
    shown.tags = vec!["meant".into()];
    let mut hidden = gate("gate", vec![]);
    hidden.visible = false;
    let lever = holding(
        "lever",
        vec![block("lever", vec![field("one", to("yard/gate"))])],
    );
    let mut s = Scene::new("t");
    s.entities = vec![with("yard", vec![shown, hidden]), lever];
    s
}

#[test]
fn a_name_with_a_slash_in_it_follows_like_any_other() {
    let lib = lib();
    let mut s = yard();
    rename(&mut s, &lib, &[0, 0], "north/gate").unwrap();
    assert_eq!(
        refs(&s, &[0, 1]),
        expected("yard/north/gate", "yard/north/gate/hinge")
    );
    assert!(warnings(&s, &lib).is_empty(), "{:?}", warnings(&s, &lib));
    rename(&mut s, &lib, &[0, 0], "gate").unwrap();
    assert_eq!(s, yard());
    // Such a name may spell the path of another entity: that is two.
    s.entities[0].children.push(with("north", vec![]));
    s.entities[0].children[2].children.push(Entity::new("gate"));
    let two = rename(&mut s, &lib, &[0, 0], "north/gate");
    assert!(matches!(two, Err(Clash::Two { .. })), "{two:?}");
}

/// `entity`, left out on `target`.
fn out_on(mut e: Entity, target: Target) -> Entity {
    let v = Variant {
        disabled: true,
        ..Default::default()
    };
    match target {
        Target::Pc => e.platforms.pc = Some(v),
        _ => e.platforms.n64 = Some(v),
    }
    e
}

#[test]
fn what_is_one_entity_on_some_platforms_and_another_on_others_goes_together() {
    let lib = lib();
    let pc = out_on(gate("gate", vec![]), Target::N64);
    let console = out_on(gate("gate", vec![]), Target::Pc);
    let lever = holding(
        "lever",
        vec![block("lever", vec![field("one", to("yard/gate"))])],
    );
    let mut s = Scene::new("t");
    s.entities = vec![with("yard", vec![pc, console]), lever];
    let before = s.clone();
    // One of the two alone: the reference would mean the other one there.
    let split = rename(&mut s, &lib, &[0, 0], "hatch");
    assert!(matches!(split, Err(Clash::Split { .. })), "{split:?}");
    assert_eq!(s, before);
    // The ways out it says: both of them go, or nothing refers any more.
    let said = split.unwrap_err().to_string();
    assert!(
        said.contains("move both together, or clear the reference first"),
        "{said}"
    );
    let mut together = before.clone();
    move_to(&mut together, &lib, &[&[0, 0], &[0, 1]], None, 0).unwrap();
    assert_eq!(refs(&together, &[3]), ["gate"]);
    let mut cleared = before.clone();
    cleared.entities[1].set_blocks(vec![block("lever", vec![field("one", to(""))])]);
    rename(&mut cleared, &lib, &[0, 0], "hatch").unwrap();
    // Under another name, both.
    rename(&mut s, &lib, &[0], "court").unwrap();
    assert_eq!(refs(&s, &[1]), ["court/gate"]);
}

#[test]
fn a_cell_is_not_moved_into_the_place_of_a_hidden_twin_of_another() {
    let lib = lib();
    let mut s = Scene::new("t");
    let mut hidden = cell("room");
    hidden.visible = false;
    let mut empty = with("box", vec![]);
    empty.visible = false;
    let mut door = Entity::new("door");
    door.vis = Some(VisComponent::Portal {
        size: [1.0; 3],
        a: "yard/room".into(),
        b: "other".into(),
        open: true,
        preload: 8.0,
        limit: 2.0,
        stand_in: false,
    });
    s.entities = vec![
        with("yard", vec![cell("room"), hidden]),
        empty,
        with("box", vec![cell("room")]),
        cell("other"),
        door,
    ];
    let before = s.clone();
    let lost = move_to(&mut s, &lib, &[&[0, 0]], Some(&[1]), 0);
    assert!(matches!(lost, Err(Clash::Cell { .. })), "{lost:?}");
    assert_eq!(s, before);
}

#[test]
fn what_named_nothing_or_two_and_names_one_after_the_edit_is_told() {
    let lib = lib();
    let lever = holding(
        "lever",
        vec![block(
            "lever",
            vec![field(
                "list",
                PropValue::Entities(vec!["yard/hatch".into(), "yard/gate".into()]),
            )],
        )],
    );
    let mut s = Scene::new("t");
    s.entities = vec![
        with("yard", vec![Entity::new("gate"), Entity::new("gate")]),
        lever,
    ];
    // `yard/hatch` named nothing and `yard/gate` two: each has one now.
    let follow = rename(&mut s, &lib, &[0, 0], "hatch").unwrap();
    assert_eq!(follow.count(), 0, "neither is written");
    let told: Vec<_> = follow
        .gained
        .iter()
        .map(|(h, r)| (&h[..], &r[..]))
        .collect();
    assert_eq!(told, [("lever", "yard/hatch"), ("lever", "yard/gate")]);
    // Nothing gained: nothing told.
    let follow = rename(&mut s, &lib, &[0, 1], "bolt").unwrap();
    assert!(follow.gained.is_empty(), "{:?}", follow.gained);
}

#[test]
fn a_move_into_the_place_of_a_hidden_twin_of_another_is_refused() {
    let lib = lib();
    let mut s = twins();
    // Two boxes of one name, the second with a gate of its own.
    let mut empty = with("box", vec![]);
    empty.visible = false;
    s.entities.push(empty);
    s.entities.push(with("box", vec![gate("gate", vec![])]));
    let before = s.clone();
    let two = move_to(&mut s, &lib, &[&[0, 0]], Some(&[2]), 0);
    assert!(matches!(two, Err(Clash::Two { .. })), "{two:?}");
    assert_eq!(s, before);
}

#[test]
fn a_rename_that_is_let_through_by_a_hidden_twin_is_refused() {
    let lib = lib();
    let mut s = twins();
    s.entities[0].children.push(Entity::new("hatch"));
    let before = s.clone();
    let two = rename(&mut s, &lib, &[0, 0], "hatch");
    assert!(matches!(two, Err(Clash::Two { .. })), "{two:?}");
    assert_eq!(s, before);
}

fn cell(name: &str) -> Entity {
    let mut e = Entity::new(name);
    e.vis = Some(VisComponent::Cell {
        size: [1.0; 3],
        groups: Vec::new(),
        exterior: false,
        environment: None,
    });
    e
}

fn portal(a: &str, b: &str) -> Entity {
    let mut e = Entity::new("door");
    e.vis = Some(VisComponent::Portal {
        size: [1.0; 3],
        a: a.into(),
        b: b.into(),
        open: true,
        preload: 8.0,
        limit: 2.0,
        stand_in: false,
    });
    e
}

fn cells_of(s: &Scene, path: &[usize]) -> [String; 2] {
    match &s.get(path).unwrap().vis {
        Some(VisComponent::Portal { a, b, .. }) => [a.clone(), b.clone()],
        _ => panic!("no portal there"),
    }
}

/// `house(kitchen, hall)`, `shed(kitchen)`, `door`.
fn rooms() -> Scene {
    let mut s = Scene::new("t");
    s.entities = vec![
        with("house", vec![cell("kitchen"), cell("hall")]),
        with("shed", vec![cell("kitchen")]),
        portal("kitchen", "house/hall"),
    ];
    s
}

#[test]
fn portals_follow_a_rename_and_a_move_of_their_cells() {
    let lib = lib();
    for (path, name, then) in [
        (&[0, 0][..], "galley", ["galley", "house/hall"]),
        (&[0][..], "home", ["kitchen", "home/hall"]),
        (&[0, 1][..], "lobby", ["kitchen", "house/lobby"]),
    ] {
        let mut s = rooms();
        assert_eq!(warnings(&s, &lib), [""; 0]);
        rename(&mut s, &lib, path, name).unwrap();
        assert_eq!(cells_of(&s, &[2]), then, "{name}");
        assert_eq!(warnings(&s, &lib), [""; 0], "{name}");
    }
    // A move of the house under another: the portal's longer name follows.
    let mut s = rooms();
    s.entities.push(Entity::new("town"));
    let follow = move_to(&mut s, &lib, &[&[0]], Some(&[3]), 0).unwrap();
    // (The shed's kitchen comes first now; `house/hall` says the hall still.)
    assert_eq!(cells_of(&s, &[1]), ["house/kitchen", "house/hall"]);
    assert_eq!(follow.count(), 1);
}

#[test]
fn a_portal_goes_on_meaning_the_cell_it_meant() {
    let lib = lib();
    // The shed goes first: `kitchen` alone would be its kitchen.
    let mut s = rooms();
    move_to(&mut s, &lib, &[&[1]], None, 0).unwrap();
    assert_eq!(cells_of(&s, &[2]), ["house/kitchen", "house/hall"]);
    assert_eq!(warnings(&s, &lib), [""; 0]);
    // A rename into the name of a cell that comes first.
    let mut s = rooms();
    s.entities[2] = portal("shed/kitchen", "hall");
    rename(&mut s, &lib, &[0, 1], "kitchen2").unwrap();
    assert_eq!(cells_of(&s, &[2]), ["shed/kitchen", "kitchen2"]);
    // Two cells of one path are told apart by nothing: refused.
    let mut s = rooms();
    let two = rename(&mut s, &lib, &[1], "house");
    assert!(matches!(two, Err(Clash::Cell { .. })), "{two:?}");
}

/// `lamp(bulb)`, whose bulb points at itself by `./` and at the scene.
fn lamp() -> Library {
    let mut bulb = gate("bulb", vec![]);
    bulb.blocks.push(block("other", vec![field("me", to("."))]));
    let root = with("lamp", vec![bulb]);
    let mut lib = lib();
    lib.insert_prefab("prefabs/lamp", Prefab::new(root));
    lib
}

/// `room(lamp-1[lamp(bulb, extra)])`, `guard`, and a lever that names the
/// parts from outside.
fn with_instance() -> Scene {
    let mut inst = PrefabInstance::new("prefabs/lamp");
    let mut extra = Entity::new("extra");
    extra.set_blocks(vec![block(
        "other",
        vec![
            field("near", to("./bulb")),
            field("far", to("room/lamp-1/lamp/bulb")),
            field("out", to("guard")),
        ],
    )]);
    inst.overrides = vec![Override {
        added: vec![extra],
        ..Default::default()
    }];
    let mut lamp = Entity::new("lamp-1");
    lamp.prefab = Some(inst);
    let lever = holding(
        "lever",
        vec![block(
            "lever",
            vec![field(
                "list",
                PropValue::Entities(vec![
                    "room/lamp-1".into(),
                    "room/lamp-1/lamp".into(),
                    "room/lamp-1/lamp/bulb".into(),
                    "room/lamp-1/lamp/extra".into(),
                ]),
            )],
        )],
    );
    let mut s = Scene::new("t");
    s.entities = vec![with("room", vec![lamp]), Entity::new("guard"), lever];
    s
}

fn of_added(s: &Scene, path: &[usize]) -> Vec<String> {
    let inst = s.get(path).unwrap().prefab.as_ref().unwrap();
    let blocks = inst.overrides[0].added[0].blocks();
    let fields = blocks.flat_map(|p| &p.fields);
    fields.flat_map(|f| f.value.refs()).cloned().collect()
}

#[test]
fn the_parts_of_an_instance_follow_it() {
    let lib = lamp();
    let mut s = with_instance();
    let before = warnings(&s, &lib);
    rename(&mut s, &lib, &[0, 0], "torch").unwrap();
    let lever = refs(&s, &[2]);
    assert_eq!(
        lever,
        [
            "room/torch",
            "room/torch/lamp",
            "room/torch/lamp/bulb",
            "room/torch/lamp/extra"
        ]
    );
    // `./` is the prefab's root still; a whole path follows.
    assert_eq!(
        of_added(&s, &[0, 0]),
        ["./bulb", "room/torch/lamp/bulb", "guard"]
    );
    rename(&mut s, &lib, &[1], "watch").unwrap();
    assert_eq!(of_added(&s, &[0, 0])[2], "watch");
    move_to(&mut s, &lib, &[&[0, 0]], None, 0).unwrap();
    assert_eq!(refs(&s, &[3])[2], "torch/lamp/bulb");
    assert_eq!(of_added(&s, &[0]), ["./bulb", "torch/lamp/bulb", "watch"]);
    assert_eq!(warnings(&s, &lib).len(), before.len());
}

#[test]
fn references_of_a_prefab_follow_in_its_own_document() {
    let lib = lib();
    let lever = holding(
        "lever",
        vec![block(
            "lever",
            vec![field(
                "list",
                PropValue::Entities(vec![
                    "./gate".into(),
                    "./gate/hinge".into(),
                    ".".into(),
                    "gate".into(),
                ]),
            )],
        )],
    );
    let mut s = Scene::new("t");
    s.entities = vec![with(
        "post",
        vec![with("gate", vec![Entity::new("hinge")]), lever],
    )];
    let edit = Reshape::Rename {
        path: &[0, 0],
        name: "hatch",
    };
    let follow = plan(&s, edit, Refs::Prefab, &lib).unwrap();
    follow.apply(&mut s);
    // (A whole path in a prefab is one of the scene it is put in.)
    assert_eq!(refs(&s, &[0, 1]), ["./hatch", "./hatch/hinge", ".", "gate"]);
    assert_eq!(
        follow.moved,
        [("post/gate".to_string(), "post/hatch".to_string())]
    );
    // The root's name is no part of what is written.
    s.entities[0].children[0].name = "hatch".into();
    let edit = Reshape::Rename {
        path: &[0],
        name: "pole",
    };
    assert_eq!(plan(&s, edit, Refs::Prefab, &lib).unwrap().count(), 0);
}

#[test]
fn several_entities_are_moved_and_keep_their_references() {
    let lib = lib();
    let mut s = yard();
    let follow = move_to(&mut s, &lib, &[&[0, 0], &[1]], Some(&[2]), 0).unwrap();
    let lever = refs(&s, &[0, 0]);
    assert_eq!(lever[2], "shed/guard");
    assert_eq!(lever[0], "shed/gate");
    assert_eq!(follow.count(), 10);
    assert_eq!(warnings(&s, &lib), [""; 0]);
}

#[test]
fn what_another_file_says_of_the_old_path_is_found() {
    let lib = lamp();
    let s = with_instance();
    let moved = |a: &str, b: &str| vec![(a.to_string(), b.to_string())];
    let said = |m: &[(String, String)]| still_names(&s.entities, m, &lib);
    assert!(said(&moved("guard", "watch")));
    assert!(said(&moved("room/lamp-1", "room/torch")));
    assert!(!said(&moved("shed", "barn")));
    let doors = rooms();
    let of_rooms = |m: &[(String, String)]| still_names(&doors.entities, m, &lib);
    assert!(of_rooms(&moved("house/kitchen", "house/galley")));
    assert!(!of_rooms(&moved("town/kitchen", "house/kitchen")));
    // A part of the prefab renamed in the prefab: the scene names it.
    let part = |from: &str, to: &str| still_names_part(&s.entities, "prefabs/lamp", from, to, &lib);
    assert!(part("lamp/bulb", "lamp/globe"));
    assert!(part("lamp", "light"));
    assert!(!part("lamp/shade", "lamp/hood"));
    let mut changed = with_instance();
    changed.entities.truncate(2);
    let inst = changed.entities[0].children[0].prefab.as_mut().unwrap();
    inst.overrides = vec![Override {
        target: "bulb".into(),
        visible: Some(false),
        ..Default::default()
    }];
    let part = still_names_part(
        &changed.entities,
        "prefabs/lamp",
        "lamp/bulb",
        "lamp/globe",
        &lib,
    );
    assert!(part, "an override of the part");
    // And what only an instance's own says, from the prefab's root.
    let mut extra = Entity::new("extra");
    extra.set_blocks(vec![block("other", vec![field("near", to("./bulb"))])]);
    let inst = changed.entities[0].children[0].prefab.as_mut().unwrap();
    inst.overrides = vec![Override {
        added: vec![extra],
        ..Default::default()
    }];
    let part = still_names_part(
        &changed.entities,
        "prefabs/lamp",
        "lamp/bulb",
        "lamp/globe",
        &lib,
    );
    assert!(part, "a relative reference to the part");
}
