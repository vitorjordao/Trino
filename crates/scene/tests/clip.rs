//! Entities copied, pasted, duplicated and moved (issue #333, ADR 0110):
//! where they land, their names, and what their references name afterwards.

use trino_core::VisVolume;
use trino_scene::clip::{Clip, Refs, top_level};
use trino_scene::{
    BlockOverride, BlockRef, Entity, Library, Override, Prefab, PrefabInstance, PropField,
    PropValue, PropsComponent, Scene, VisComponent,
};

/// A library with no prefab in it.
fn lib() -> Library {
    Library::default()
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

/// Every name path of the scene, in order.
fn names(s: &Scene) -> Vec<String> {
    let mut out = Vec::new();
    s.walk(|p, _| out.push(Refs::Scene.name(s, p).unwrap()));
    out
}

/// Every reference in the blocks of the entity at `path`, in order.
fn refs(s: &Scene, path: &[usize]) -> Vec<String> {
    let blocks = s.get(path).unwrap().blocks();
    let fields = blocks.flat_map(|p| &p.fields);
    fields.flat_map(|f| f.value.refs()).cloned().collect()
}

/// `yard(gate, lever)`, `guard`: the lever holds a reference of every kind
/// there is to the gate, to itself, to what is under the gate and to the guard.
fn yard() -> Scene {
    let mut s = Scene::new("t");
    let all = |r: &str| {
        let block = BlockRef {
            entity: r.into(),
            nth: 1,
        };
        vec![
            field("one", to(r)),
            field("list", PropValue::Entities(vec!["guard".into(), r.into()])),
            field("block", PropValue::Block(block.clone())),
            field("blocks", PropValue::Blocks(vec![block.clone()])),
            field("inside", PropValue::Struct(vec![field("deep", to(r))])),
            field(
                "stops",
                PropValue::Structs(vec![vec![], vec![field("b", PropValue::Block(block))]]),
            ),
        ]
    };
    let mut lever = Entity::new("lever");
    lever.set_blocks(vec![
        block("lever", all("yard/gate")),
        block("other", vec![field("me", to("yard/lever"))]),
        block("other", vec![field("hinge", to("yard/gate/hinge"))]),
    ]);
    let gate = with("gate", vec![Entity::new("hinge")]);
    s.entities = vec![with("yard", vec![gate, lever]), Entity::new("guard")];
    s
}

const OF_THE_LEVER: [&str; 9] = [
    "yard/gate-2",
    "guard",
    "yard/gate-2",
    "yard/gate-2",
    "yard/gate-2",
    "yard/gate-2",
    "yard/gate-2",
    "yard/lever-2",
    "yard/gate-2/hinge",
];

#[test]
fn what_is_copied_together_refers_to_the_copies() {
    let mut s = yard();
    let clip = Clip::of(&s, &[vec![0, 1], vec![0, 0]], Refs::Scene, &lib());
    assert_eq!(clip.from, ["yard/gate", "yard/lever"]);
    let text = clip.to_ron();
    assert!(text.starts_with("// trino copy from [\"yard/gate\",\"yard/lever\"]\n["));
    let read = Clip::from_ron(&text).unwrap();
    assert_eq!(read, clip);
    let new = read.paste(&mut s, Some(&[0]), usize::MAX, Refs::Scene, &lib());
    assert_eq!(new.unwrap(), [vec![0, 2], vec![0, 3]]);
    assert_eq!(refs(&s, &[0, 3]), OF_THE_LEVER);
    // Those that were copied are as they were.
    assert_eq!(s.entities[0].children[..2], yard().entities[0].children[..]);

    // Pasted under another parent, by the path they have there.
    let new = clip
        .paste(&mut s, Some(&[1]), 0, Refs::Scene, &lib())
        .unwrap();
    assert_eq!(new, [vec![1, 0], vec![1, 1]]);
    assert_eq!(s.get(&[1, 0]).unwrap().name, "gate-3");
    assert_eq!(refs(&s, &[1, 1])[7], "guard/lever-3");
    assert_eq!(refs(&s, &[1, 1])[8], "guard/gate-3/hinge");
}

/// The lever alone: the gate it opens is not copied, and stays the one.
#[test]
fn a_reference_to_what_was_not_copied_is_kept() {
    let mut s = yard();
    let clip = Clip::of(&s, &[vec![0, 1]], Refs::Scene, &lib());
    // One entity is written alone: any reader of an entity reads it.
    let alone: Entity = ron::from_str(&clip.to_ron()).unwrap();
    assert_eq!(alone, s.entities[0].children[1]);
    clip.paste(&mut s, None, usize::MAX, Refs::Scene, &lib())
        .unwrap();
    let mut kept = OF_THE_LEVER.map(|r| r.replace("gate-2", "gate"));
    kept[7] = "lever-2".into();
    assert_eq!(refs(&s, &[2]), kept);
}

/// `yard-door` starts as `yard` does, and is another entity.
#[test]
fn a_name_that_only_starts_like_a_copied_one_is_kept() {
    let mut s = yard();
    let near = vec!["yard-door", "yard-door/lock", "yar", "yard/gate", "a/yard"];
    let near = near.into_iter().map(|r| field("to", to(r))).collect();
    s.entities[0].children[1].set_blocks(vec![block("x", near)]);
    s.entities.push(Entity::new("yard-door"));
    s.duplicate(&[vec![0]], Refs::Scene, &lib(), |_| ());
    assert_eq!(
        refs(&s, &[1, 1]),
        [
            "yard-door",
            "yard-door/lock",
            "yar",
            "yard-2/gate",
            "a/yard"
        ]
    );
}

/// Of two entities with one path a reference means the first, and so it does
/// among their copies.
#[test]
fn of_two_with_one_path_the_first_is_meant() {
    let mut lever = Entity::new("lever");
    lever.set_blocks(vec![block("x", vec![field("to", to("gate"))])]);
    let mut s = Scene::new("t");
    s.entities = vec![Entity::new("gate"), Entity::new("gate"), lever];
    let all = [vec![0], vec![1], vec![2]];
    let clip = Clip::of(&s, &all, Refs::Scene, &lib());
    clip.paste(&mut s, None, usize::MAX, Refs::Scene, &lib());
    assert_eq!(names(&s)[3..], ["gate-2", "gate-3", "lever-2"]);
    assert_eq!(refs(&s, &[5]), ["gate-2"]);
}

/// The number a copy gets is taken for those after it.
#[test]
fn a_number_is_given_once() {
    let mut s = Scene::new("t");
    s.entities = vec![Entity::new("crate")];
    let clip = Clip {
        entities: ["crate", "crate-2", "crate"].map(Entity::new).to_vec(),
        from: ["crate", "crate-2", "crate"].map(String::from).to_vec(),
    };
    clip.paste(&mut s, None, usize::MAX, Refs::Scene, &lib());
    assert_eq!(names(&s), ["crate", "crate-2", "crate-2-2", "crate-3"]);
}

/// A `/` in a name is not where a path ends.
#[test]
fn a_name_may_have_a_slash() {
    let mut own = Entity::new("a/b");
    own.set_blocks(vec![block("x", vec![field("to", to("top/a/b"))])]);
    let mut s = Scene::new("t");
    s.entities = vec![with("top", vec![own])];
    let mut pasted = s.clone();
    s.duplicate(&[vec![0, 0]], Refs::Scene, &lib(), |_| ());
    assert_eq!(refs(&s, &[0, 1]), ["top/a/b-2"]);
    let clip = Clip::of(&pasted, &[vec![0, 0]], Refs::Scene, &lib());
    clip.paste(&mut pasted, Some(&[0]), 1, Refs::Scene, &lib());
    assert_eq!(pasted, s);
}

/// The parent copied whole: a reference under it is found by the longest path
/// that was copied, not by a name that only starts the same.
#[test]
fn a_subtree_goes_with_its_own_references() {
    let mut s = yard();
    let mut other = Entity::new("yard-door");
    let near = vec![field("a", to("yard-door")), field("b", to("yard/lever"))];
    other.set_blocks(vec![block("x", near)]);
    s.entities.push(other);
    let picked = [vec![2], vec![0], vec![0, 1]];
    let clip = Clip::of(&s, &picked, Refs::Scene, &lib());
    assert_eq!(clip.from, ["yard", "yard-door"], "each once");
    let new = clip.paste(&mut s, None, 1, Refs::Scene, &lib()).unwrap();
    assert_eq!(new, [vec![1], vec![2]]);
    assert_eq!(refs(&s, &[2]), ["yard-door-2", "yard-2/lever"]);
    assert_eq!(refs(&s, &[1, 1])[0], "yard-2/gate");
    assert_eq!(refs(&s, &[1, 1])[1], "guard");
}

/// In a prefab's document a reference is `./x`, and `.` is the root. The same
/// text goes from a prefab to a scene and back.
#[test]
fn a_prefab_refers_from_its_root() {
    let mut lamp = Scene::new("lamp");
    let mut switch = Entity::new("switch");
    let ways = vec![
        field("bulb", to("./arm/bulb")),
        field("root", to(".")),
        field("base", to("./base")),
        field("none", to("")),
    ];
    switch.set_blocks(vec![block("switch", ways)]);
    let arm = with("arm", vec![Entity::new("bulb"), switch]);
    lamp.entities = vec![with("lamp", vec![Entity::new("base"), arm])];

    let clip = Clip::of(&lamp, &[vec![0, 1]], Refs::Prefab, &lib());
    assert_eq!(clip.from, ["./arm"]);
    let mut there = lamp.clone();
    let pasted = clip
        .clone()
        .paste(&mut there, Some(&[0]), 9, Refs::Prefab, &lib());
    assert_eq!(pasted.unwrap(), [vec![0, 2]]);
    let now = refs(&there, &[0, 2, 1]);
    assert_eq!(now, ["./arm-2/bulb", ".", "./base", ""]);

    // Into a scene, and the whole prefab, whose root has a name there.
    let mut s = Scene::new("s");
    clip.paste(&mut s, None, 0, Refs::Scene, &lib()).unwrap();
    assert_eq!(refs(&s, &[0, 1])[0], "arm/bulb");
    let whole = Clip::of(&lamp, &[vec![0]], Refs::Prefab, &lib());
    whole.paste(&mut s, None, 1, Refs::Scene, &lib()).unwrap();
    let now = refs(&s, &[1, 1, 1]);
    assert_eq!(now, ["lamp/arm/bulb", "lamp", "lamp/base", ""]);

    // And from the scene into the prefab.
    let back = Clip::of(&s, &[vec![0]], Refs::Scene, &lib());
    back.paste(&mut lamp, Some(&[0, 0]), 0, Refs::Prefab, &lib())
        .unwrap();
    assert_eq!(refs(&lamp, &[0, 0, 0, 1])[0], "./base/arm-2/bulb");
}

/// What an instance changes in its parts refers to entities of the scene by
/// their path, and to its own parts by `./x`, which is not the document's.
#[test]
fn the_overrides_of_an_instance_follow_too() {
    let mut inst = PrefabInstance::new("prefabs/lamp");
    let three = || {
        let own = [("own", "./gate"), ("root", ".")].map(|(k, r)| field(k, to(r)));
        [vec![field("to", to("gate"))], own.to_vec()].concat()
    };
    let blocks = BlockOverride {
        kind: "x".into(),
        fields: three(),
        ..Default::default()
    };
    let mut more = Entity::new("bulb");
    more.set_blocks(vec![block("x", three())]);
    inst.overrides.push(Override {
        target: "arm".into(),
        props: three(),
        blocks: vec![blocks],
        added: vec![with("more", vec![more])],
        ..Default::default()
    });
    let mut lamp = Entity::new("lamp");
    lamp.prefab = Some(inst);
    let mut s = Scene::new("t");
    s.entities = vec![Entity::new("gate"), lamp];
    let both = [vec![0], vec![1]];
    let of = |e: &Entity| {
        let o = &e.prefab.as_ref().unwrap().overrides[0];
        let fields = o.props.iter().chain(&o.blocks[0].fields);
        let more = o.added[0].children[0].blocks().flat_map(|p| &p.fields);
        let refs = fields.chain(more).flat_map(|f| f.value.refs());
        refs.cloned().collect::<Vec<_>>()
    };
    s.duplicate(&both, Refs::Scene, &lib(), |_| ());
    assert_eq!(names(&s), ["gate", "gate-2", "lamp", "lamp-2"]);
    let want = ["gate-2", "./gate", "."].repeat(3);
    assert_eq!(of(&s.entities[3]), want);
    let was = ["gate", "./gate", "."].repeat(3);
    assert_eq!(of(&s.entities[2]), was);

    // In a prefab's document `./gate` is the document's, but not in an
    // override: neither is a reference turned into one there, for it would be a
    // part of the lamp. As it was written, the check of the prefab names it.
    let mut into = Scene::new("p");
    into.entities = vec![with("root", vec![Entity::new("gate")])];
    let clip = Clip::of(&s, &[vec![0], vec![2]], Refs::Scene, &lib());
    clip.paste(&mut into, Some(&[0]), 9, Refs::Prefab, &lib());
    assert_eq!(names(&into)[2..], ["root/gate-2", "root/lamp"]);
    assert_eq!(of(into.get(&[0, 2]).unwrap()), was);
    let wrong = Prefab::new(into.entities[0].clone()).absolute_refs();
    assert_eq!(wrong.len(), 3, "{wrong:?}");
    assert!(wrong[0].contains("refers to `gate`"), "{wrong:?}");

    let mut root = Scene::new("p");
    root.entities = vec![with(
        "root",
        vec![Entity::new("gate"), s.entities[2].clone()],
    )];
    let kids = [vec![0, 0], vec![0, 1]];
    root.duplicate(&kids, Refs::Prefab, &lib(), |_| ());
    assert_eq!(of(root.get(&[0, 3]).unwrap()), was);
    // Nor is `.` the root that is copied with it.
    let whole = Clip::of(&root, &[vec![0]], Refs::Prefab, &lib());
    assert_eq!(whole.from, ["."]);
    whole.paste(&mut s, None, 9, Refs::Scene, &lib()).unwrap();
    assert_eq!(of(s.get(&[4, 2]).unwrap()), was);
}

fn cell(name: &str) -> Entity {
    let mut e = Entity::new(name);
    let (size, groups) = ([2.0; 3], Vec::new());
    e.vis = Some(VisComponent::Cell {
        size,
        groups,
        exterior: false,
        environment: None,
    });
    e
}

fn portal(name: &str, a: &str, b: &str) -> Entity {
    let mut e = Entity::new(name);
    let (size, a, b) = ([2.0; 3], a.into(), b.into());
    e.vis = Some(VisComponent::Portal {
        size,
        a,
        b,
        open: true,
        preload: 8.0,
        limit: 2.0,
        stand_in: false,
    });
    e
}

fn instance(name: &str, of: &str) -> Entity {
    let mut e = Entity::new(name);
    e.prefab = Some(PrefabInstance::new(of));
    e
}

/// The cells the portal at `path` names.
fn ends(s: &Scene, path: &[usize]) -> [String; 2] {
    match &s.get(path).unwrap().vis {
        Some(VisComponent::Portal { a, b, .. }) => [a.clone(), b.clone()],
        _ => panic!("no portal"),
    }
}

/// `inn(bar)`, a prefab whose root has the name its instances have.
fn inns() -> Library {
    let mut lib = Library::default();
    let inn = with("inn", vec![cell("bar")]);
    lib.prefabs.insert("inn".into(), Prefab::new(inn));
    lib
}

/// So does what an instance adds under a part (issue #334), with the portals in
/// it.
#[test]
fn what_an_instance_adds_follows_too() {
    let mut blade = with("blade", vec![Entity::new("tip")]);
    let two = vec![field("to", to("gate")), field("own", to("./arm"))];
    blade.children[0].props = Some(block("x", two));
    let mut hole = Entity::new("hole");
    hole.vis = Some(VisComponent::Portal {
        size: [1.0; 3],
        a: "gate".into(),
        b: "yard".into(),
        open: true,
        preload: 8.0,
        limit: 2.0,
        stand_in: false,
    });
    let mut inst = PrefabInstance::new("prefabs/lamp");
    inst.overrides.push(Override {
        target: "arm".into(),
        added: vec![blade, hole],
        ..Default::default()
    });
    let mut lamp = Entity::new("lamp");
    lamp.prefab = Some(inst);
    let mut gate = Entity::new("gate");
    gate.vis = Some(VisComponent::Cell {
        size: [1.0; 3],
        groups: Vec::new(),
        exterior: false,
        environment: None,
    });
    let mut s = Scene::new("t");
    s.entities = vec![gate, lamp];
    s.duplicate(
        &[vec![0], vec![1]],
        Refs::Scene,
        &Library::default(),
        |_| (),
    );
    let of = |at: usize| {
        let added = &s.entities[at].prefab.as_ref().unwrap().overrides[0].added;
        let fields = &added[0].children[0].props.as_ref().unwrap().fields;
        let mut all: Vec<String> = fields
            .iter()
            .flat_map(|f| f.value.refs())
            .cloned()
            .collect();
        if let Some(VisComponent::Portal { a, b, .. }) = &added[1].vis {
            all.extend([a.clone(), b.clone()]);
        }
        all
    };
    assert_eq!(of(2), ["gate", "./arm", "gate", "yard"]);
    assert_eq!(of(3), ["gate-2", "./arm", "gate-2", "yard"]);
}

/// A portal names its cells by the end of their paths.
#[test]
fn a_portal_joins_the_cells_copied_with_it() {
    let lib = inns();
    let mut s = Scene::new("t");
    s.entities = vec![
        with("house", vec![cell("room"), portal("door", "room", "hall")]),
        cell("hall"),
        portal("door", "house/room", "inn/inn/bar"),
        portal("door", "house/room", "inn/bar"),
        portal("door", "nowhere", "bar"),
        instance("inn", "inn"),
    ];
    let mut all = s.clone();
    let each: Vec<_> = (0..6).map(|i| vec![i]).collect();
    all.duplicate(&each, Refs::Scene, &lib, |_| ());
    assert_eq!(ends(&all, &[1, 1]), ["house-2/room", "hall-2"]);
    assert_eq!(ends(&all, &[5]), ["house-2/room", "inn-2/inn/bar"]);
    // By the instance and the cell, without the prefab's root between them.
    assert_eq!(ends(&all, &[7]), ["house-2/room", "inn-2/inn/bar"]);
    assert_eq!(ends(&all, &[9]), ["nowhere", "inn-2/inn/bar"]);
    assert_eq!(ends(&all, &[0, 1]), ["room", "hall"]);
    let warned = trino_scene::resolve(&all, &lib, 0.0).warnings;
    assert!(warned.iter().all(|w| w.contains("nowhere")), "{warned:?}");
    // The house without the hall.
    s.duplicate(&[vec![0]], Refs::Scene, &lib, |_| ());
    assert_eq!(ends(&s, &[1, 1]), ["house-2/room", "hall"]);
}

/// An instance adds another one to its prefab, and the cell is in that: of a
/// prefab that has none itself, and of the same prefab, which is not inside
/// itself there.
#[test]
fn a_portal_joins_the_cells_of_what_an_instance_adds() {
    let mut lib = inns();
    let hut = with("hut", vec![Entity::new("wall")]);
    lib.prefabs.insert("hut".into(), Prefab::new(hut));
    let adds = |of: &str, name: &str, more: Entity| {
        let mut e = instance(name, of);
        let more = Override {
            added: vec![more],
            ..Default::default()
        };
        e.prefab.as_mut().unwrap().overrides.push(more);
        e
    };
    for (house, room) in [
        (adds("hut", "house", instance("inn", "inn")), "inn/inn/bar"),
        (
            adds("hut", "house", adds("hut", "shed", cell("loft"))),
            "shed/hut/loft",
        ),
    ] {
        let mut s = Scene::new("t");
        s.entities = vec![house, portal("door", room, room)];
        assert_eq!(joins(&marked(&s), &lib).len(), 1, "it joins the first");
        s.duplicate(&[vec![0], vec![1]], Refs::Scene, &lib, |_| ());
        let copy = format!("house-2/hut/{room}");
        assert_eq!(ends(&s, &[3]), [&copy[..], &copy[..]]);
        assert_eq!(ends(&s, &[2]), [room, room]);
    }
}

/// The first part of a prefab is not the first child its instance has beside
/// them: a copy of that child has no cell of the prefab in it.
#[test]
fn a_part_of_a_prefab_is_not_a_child_of_its_instance() {
    let mut s = Scene::new("t");
    s.entities = vec![instance("inn", "inn")];
    s.entities[0].children = vec![with("yard", vec![portal("door", "bar", "bar")])];
    s.duplicate(&[vec![0, 0]], Refs::Scene, &inns(), |_| ());
    assert_eq!(ends(&s, &[0, 1, 0]), ["bar", "bar"], "as it was written");
}

/// `s`, with a mark on each entity of the root.
fn marked(s: &Scene) -> Scene {
    let mut s = s.clone();
    for e in &mut s.entities {
        e.tags = vec![e.name.clone()];
    }
    s
}

/// In a prefab's document a portal may name the root, which no reference does.
#[test]
fn a_portal_of_a_prefab_joins_the_cells_copied_with_it() {
    let lib = inns();
    let mut doc = Scene::new("p");
    let inside = vec![
        cell("room"),
        portal("door", "house/room", "house/inn/inn/bar"),
        instance("inn", "inn"),
        portal("way", "house", "room"),
    ];
    doc.entities = vec![with("house", inside)];
    doc.entities[0].vis = cell("").vis;
    let parts: Vec<_> = (0..4).map(|i| vec![0, i]).collect();

    let mut here = doc.clone();
    here.duplicate(&parts, Refs::Prefab, &lib, |_| ());
    assert_eq!(ends(&here, &[0, 3]), ["room-2", "inn-2/inn/bar"]);
    assert_eq!(ends(&here, &[0, 7]), ["house", "room-2"]);

    // The whole of it, in a scene that has a house with a room.
    let mut s = Scene::new("t");
    s.entities = vec![with("house", vec![cell("room")])];
    let clip = Clip::of(&doc, &[vec![0]], Refs::Prefab, &lib);
    let text = Clip::from_ron(&clip.to_ron()).unwrap();
    text.paste(&mut s, None, 1, Refs::Scene, &lib).unwrap();
    let way = ["house-2/room", "house-2/inn/inn/bar"];
    assert_eq!(ends(&s, &[1, 1]), way);
    assert_eq!(ends(&s, &[1, 3]), ["house-2", "house-2/room"]);
}

/// A cell that is not copied stays the portal's, though a copied one has the
/// same name; and no new name is that of a cell in an instance.
#[test]
fn a_portal_never_joins_another_room() {
    let mut s = Scene::new("t");
    let door = portal("door", "room", "house/room");
    s.entities = vec![cell("room"), with("house", vec![cell("room"), door])];
    let clip = Clip::of(&s, &[vec![1]], Refs::Scene, &lib());
    assert_eq!(
        ends_of(&clip.entities[0].children[1]),
        ["/room", "house/room"]
    );
    clip.paste(&mut s, None, 9, Refs::Scene, &lib()).unwrap();
    assert_eq!(ends(&s, &[2, 1]), ["room", "house-2/room"]);

    let mut lib = inns();
    let bars = with("inn", vec![cell("bar"), cell("bar-2")]);
    lib.prefabs.insert("inn".into(), Prefab::new(bars));
    let mut s = Scene::new("t");
    s.entities = vec![
        cell("bar"),
        instance("inn", "inn"),
        portal("door", "bar", "inn/bar-2"),
    ];
    s.duplicate(&[vec![0], vec![2]], Refs::Scene, &lib, |_| ());
    assert_eq!(names(&s), ["bar", "bar-3", "inn", "door", "door-2"]);
    assert_eq!(ends(&s, &[4]), ["bar-3", "inn/bar-2"]);

    // Nor that of one in an instance that is copied with it.
    let bar = with("inn", vec![cell("bar-2")]);
    lib.prefabs.insert("inn".into(), Prefab::new(bar));
    s.entities = vec![
        instance("inn", "inn"),
        cell("bar"),
        portal("door", "bar", "bar-2"),
    ];
    let clip = Clip::of(&s, &[vec![0], vec![1], vec![2]], Refs::Scene, &lib);
    let mut there = Scene::new("t");
    there.entities = vec![Entity::new("bar")];
    clip.paste(&mut there, None, 9, Refs::Scene, &lib).unwrap();
    assert_eq!(names(&there)[1..], ["inn", "bar-3", "door"]);
    assert_eq!(ends(&there, &[3]), ["bar-3", "inn/inn/bar-2"]);

    // A text written by hand names them as a file does.
    let size = "size: (2.0, 2.0, 2.0)";
    let text = format!(
        "(name: \"house\", children: [(name: \"room\", vis: Some(Cell({size}))), \
         (name: \"door\", vis: Some(Portal({size}, a: \"room\", b: \"hall\")))])"
    );
    let mut s = Scene::new("t");
    s.entities = vec![with("house", vec![cell("room")]), cell("hall")];
    let clip = Clip::from_ron(&text).unwrap();
    clip.paste(&mut s, None, 9, Refs::Scene, &lib).unwrap();
    assert_eq!(ends(&s, &[2, 1]), ["house-2/room", "hall"]);
}

fn ends_of(e: &Entity) -> [String; 2] {
    let mut s = Scene::new("t");
    s.entities = vec![e.clone()];
    ends(&s, &[0])
}

/// Numbers from a seed.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn one<T: Clone>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())].clone()
    }
}

/// What a portal joins, as the scene is drawn: for each end, the mark of the
/// entity the cell is or is in, where that entity is, and the path below it.
type Joins = [(String, Vec<usize>, String); 2];

fn joins(s: &Scene, lib: &Library) -> Vec<(Vec<usize>, Joins)> {
    let out = trino_scene::resolve(s, lib, 0.0);
    let cells = out.items.iter();
    let cells = cells.filter(|i| matches!(i.vis, Some(VisVolume::Cell { .. })));
    let cells: Vec<_> = cells
        .map(|i| {
            let name = Refs::Scene.name(s, &i.owner).unwrap();
            let mark = s.get(&i.owner).unwrap().tags[0].clone();
            (mark, i.owner.clone(), i.name[name.len()..].to_string())
        })
        .collect();
    let of = |vis: &Option<VisVolume>| match vis {
        Some(VisVolume::Portal { a, b, .. }) => {
            Some([a, b].map(|c| cells[usize::from(*c)].clone()))
        }
        _ => None,
    };
    let items = out.items.iter();
    items
        .filter_map(|i| Some((i.owner.clone(), of(&i.vis)?)))
        .collect()
}

const PREFABS: [&str; 7] = ["inn", "house", "loop", "street", "there", "back", "crates"];

/// The portal `e` is, or adds to its prefab.
fn portal_of(e: &mut Entity) -> Option<&mut Entity> {
    if matches!(e.vis, Some(VisComponent::Portal { .. })) {
        return Some(e);
    }
    let changes = e.prefab.iter_mut().flat_map(|i| &mut i.overrides);
    changes.flat_map(|o| &mut o.added).find_map(portal_of)
}

/// Some entities of few names, each with a mark; the portals name cells there
/// are by the ends of their paths.
fn some_scene(dice: &mut Dice, lib: &Library, refs: Refs, mark: &str) -> Scene {
    let all = ["room", "bar", "inn", "house", "room-2", "house-2"];
    let mut s = Scene::new("t");
    if refs == Refs::Prefab {
        s.entities.push(Entity::new("house"));
        s.entities[0].tags = vec![format!("{mark}root")];
    }
    for n in 0..3 + dice.below(7) {
        let name = dice.one(&all);
        let mut e = match dice.below(8) {
            0..=2 => cell(name),
            3 | 4 => portal(name, "", ""),
            5 | 6 => {
                let mut e = instance(name, dice.one(&PREFABS));
                // What it has beside its prefab's own.
                let more = match dice.below(6) {
                    0 => cell(dice.one(&all)),
                    1 => portal(dice.one(&all), "", ""),
                    // (Of the same prefab too, which is no circle there.)
                    2 | 3 => instance(dice.one(&all), dice.one(&PREFABS)),
                    _ => Entity::new("more"),
                };
                e.prefab.as_mut().unwrap().overrides.push(Override {
                    added: vec![more],
                    ..Default::default()
                });
                e
            }
            _ => Entity::new(name),
        };
        e.tags = vec![format!("{mark}{n}")];
        e.visible = dice.below(10) > 0 || e.vis.is_none();
        let mut places = Vec::new();
        s.walk(|p, _| places.push(p.to_vec()));
        if refs == Refs::Scene {
            places.push(Vec::new());
        }
        match &dice.one(&places)[..] {
            [] => s.entities.push(e),
            p => s.get_mut(p).unwrap().children.push(e),
        }
    }
    let items = trino_scene::resolve(&s, lib, 0.0).items;
    let cells = items.iter();
    let cells = cells.filter(|i| matches!(i.vis, Some(VisVolume::Cell { .. })));
    let cells: Vec<String> = cells.map(|i| i.name.clone()).collect();
    let mut portals = Vec::new();
    s.walk(|p, e| {
        if portal_of(&mut e.clone()).is_some() {
            portals.push(p.to_vec());
        }
    });
    for p in portals {
        let mut end = || {
            let Some(whole) = (!cells.is_empty()).then(|| dice.one(&cells)) else {
                return "none".to_string();
            };
            let from = whole.match_indices('/').map(|(i, _)| i + 1);
            let from: Vec<usize> = std::iter::once(0).chain(from).collect();
            whole[dice.one(&from)..].to_string()
        };
        let (size, a, b) = ([1.0; 3], end(), end());
        let vis = Some(VisComponent::Portal {
            size,
            a,
            b,
            open: true,
            preload: 8.0,
            limit: 2.0,
            stand_in: false,
        });
        portal_of(s.get_mut(&p).unwrap()).unwrap().vis = vis;
    }
    s
}

/// Over many documents of few names, by what is drawn: the copy of a portal
/// joins the copies of the cells copied with it and the same cells as before
/// otherwise, and no other portal joins another cell than it did.
#[test]
fn portals_of_copies_join_what_they_meant() {
    let mut lib = inns();
    let rooms = vec![cell("room"), instance("inn", "inn"), cell("room-2")];
    let house = with("house", rooms);
    lib.prefabs.insert("house".into(), Prefab::new(house));
    let turns = with("loop", vec![cell("bar"), instance("again", "loop")]);
    lib.prefabs.insert("loop".into(), Prefab::new(turns));
    // (No cell of its own: in the prefab in it, each in the other, none.)
    let street = with("street", vec![instance("inn", "inn")]);
    let there = with("there", vec![instance("back", "back")]);
    let back = with("back", vec![instance("there", "there"), cell("bar")]);
    let crates = with("crates", vec![Entity::new("room")]);
    for prefab in [street, there, back, crates] {
        lib.prefabs.insert(prefab.name.clone(), Prefab::new(prefab));
    }
    let mut dice = Dice(0x2545_f491_4f6c_dd1d);
    let (mut to_copies, mut to_others) = (0, 0);
    for round in 0..4_000 {
        let kinds = [Refs::Scene, Refs::Prefab];
        let refs = dice.one(&kinds);
        let before = some_scene(&mut dice, &lib, refs, "a");
        let mut paths = Vec::new();
        before.walk(|p, _| paths.push(p.to_vec()));
        let picked: Vec<_> = (0..1 + dice.below(4)).map(|_| dice.one(&paths)).collect();
        let mut top = top_level(&picked);
        let (mut after, mut same) = (before.clone(), true);
        let new = if dice.below(2) == 0 {
            // (A prefab has one root.)
            top.retain(|p| refs == Refs::Scene || p.len() > 1);
            after.duplicate(&top, refs, &lib, |_| ())
        } else {
            // As text, anywhere in another document or to the end of this one:
            // before a cell of the root that a portal means, that portal can not
            // be told from one of the copy (ADR 0110).
            let clip = Clip::of(&before, &top, refs, &lib);
            let clip = Clip::from_ron(&clip.to_ron()).unwrap();
            let mut there = refs;
            let mut at = usize::MAX;
            same = dice.below(2) == 0;
            if !same {
                there = dice.one(&kinds);
                after = some_scene(&mut dice, &lib, there, "b");
                at = dice.below(4);
            }
            let parent = (there == Refs::Prefab).then_some(&[0][..]);
            clip.paste(&mut after, parent, at, there, &lib).unwrap()
        };
        let was = joins(&before, &lib);
        let is = joins(&after, &lib);
        let mark = |s: &Scene, p: &[usize]| s.get(p).unwrap().tags[0].clone();
        let copied = |p: &Vec<usize>| top.iter().any(|t| p.starts_with(t));
        let copy = |p: &Vec<usize>| new.iter().any(|t| p.starts_with(t));
        for (portal, meant) in &was {
            for is_copy in [false, true] {
                if if is_copy { !copied(portal) } else { !same } {
                    continue;
                }
                let own = mark(&before, portal);
                let now = is
                    .iter()
                    .find(|(p, _)| copy(p) == is_copy && mark(&after, p) == own);
                for (end, (cell, at, below)) in meant.iter().enumerate() {
                    let with_it = is_copy && copied(at);
                    if !with_it && !same {
                        continue;
                    }
                    let say = || format!("round {round}: {own} end {end}\n{before:?}\n{after:?}");
                    let Some((_, joined)) = now else {
                        // (Its other end may be in no copy.)
                        assert!(!same, "joins nothing, {}", say());
                        continue;
                    };
                    let (is_cell, is_at, is_below) = &joined[end];
                    let right = (is_cell, copy(is_at), is_below) == (cell, with_it, below);
                    assert!(right, "joins {:?}, {}", joined[end], say());
                    *if with_it {
                        &mut to_copies
                    } else {
                        &mut to_others
                    } += 1;
                }
            }
        }
    }
    assert!(
        to_copies > 1_000 && to_others > 1_000,
        "{to_copies} {to_others}"
    );
}

/// A portal and a cell copied in a scene of many instances: what no portal can
/// name is not gone into, whatever is copied and however often it is pasted.
#[test]
#[cfg(debug_assertions)]
fn a_copy_opens_only_what_has_cells() {
    use trino_scene::tally::visited;
    let mut lib = inns();
    let parts = (0..50).map(|i| Entity::new(format!("part{i}"))).collect();
    lib.prefabs
        .insert("rack".into(), Prefab::new(with("rack", parts)));
    let door = portal("door", "room", "inn/bar");
    let mut s = Scene::new("t");
    s.entities = vec![
        with("house", vec![cell("room"), door, instance("rack", "rack")]),
        instance("inn", "inn"),
    ];
    s.entities
        .extend((0..1_000).map(|i| instance(&format!("rack{i}"), "rack")));
    let from = visited();
    let clip = Clip::of(&s, &[vec![0], vec![2]], Refs::Scene, &lib);
    for _ in 0..5 {
        clip.clone()
            .paste(&mut s, None, 9_999, Refs::Scene, &lib)
            .unwrap();
    }
    assert_eq!(ends(&s, &[1_010, 1]), ["house-6/room", "inn/bar"]);
    // (Its names, then its cells, for each paste.)
    let each = (visited() - from) / 6;
    assert!(each < 2 * 1_100, "{each} entities for each");
}

#[test]
fn a_copy_written_by_hand_is_read() {
    let two = ["a", "b"].map(Entity::new).to_vec();
    let one = Clip::from_ron("(name: \"a\")").unwrap();
    assert_eq!(
        (one.entities, one.from),
        (two[..1].to_vec(), vec!["a".into()])
    );
    for text in [
        "[(name: \"a\"), (name: \"b\")]",
        "(name: \"a\"), (name: \"b\"),",
        " \n(name: \"a\"),\n// the second\n(name: \"b\") // here\n",
        // A first line that is not of as many.
        "// trino copy from [\"x/a\"]\n[(name: \"a\"), (name: \"b\")]",
        "// trino copy from what\n[(name: \"a\"), (name: \"b\")]",
    ] {
        let clip = Clip::from_ron(text).unwrap();
        assert_eq!((clip.entities, clip.from.len()), (two.clone(), 2), "{text}");
        assert_eq!(clip.from, ["a", "b"], "{text}");
    }
    // What an entity does not have is not left out in silence.
    for (text, says) in [
        ("(name: \"a\", wings: (span: 2.0))", "`wings` is nothing"),
        (
            "[(name: \"a\"), (name: \"b\", children: [(name: \"c\", tail: 1)])]",
            "`tail` is nothing",
        ),
        (
            "(name: \"a\"), (name: \"b\", fins: []),",
            "`fins` is nothing",
        ),
        (
            "(version: 12, name: \"t\", entities: [(name: \"a\")])",
            "whole scene",
        ),
        ("(version: 12, root: (name: \"a\"))", "whole prefab"),
    ] {
        let wrong = Clip::from_ron(text).unwrap_err();
        assert!(wrong.contains(says), "{text}: {wrong}");
    }
    let whole = yard().to_ron();
    assert!(Clip::from_ron(&whole).unwrap_err().contains("whole scene"));
    for text in [
        "",
        "hello",
        "[]",
        "(nam: \"a\")",
        "[(name: \"a\"), 3]",
        "// a",
    ] {
        assert!(Clip::from_ron(text).is_err(), "{text}");
    }
    let wrong = Clip::from_ron("(name: 3)").unwrap_err();
    assert!(wrong.contains("1:8"), "{wrong}");
}

/// `a(a0 a1(x) a2) b(b0) c`.
fn tree() -> Scene {
    let new = |n: &str| Entity::new(n);
    let mut s = Scene::new("t");
    let a = vec![new("a0"), with("a1", vec![new("x")]), new("a2")];
    s.entities = vec![with("a", a), with("b", vec![new("b0")]), new("c")];
    s
}

#[test]
fn several_move_to_a_place_and_keep_their_order() {
    let moved = |paths: &[&[usize]], to: Option<&[usize]>, at: usize| {
        let mut s = tree();
        let paths: Vec<_> = paths.iter().map(|p| p.to_vec()).collect();
        let picked: Vec<String> = top_level(&paths)
            .iter()
            .map(|p| s.get(p).unwrap().name.clone())
            .collect();
        let new = s.move_to(&paths, to, at)?;
        let there = new.iter().map(|p| s.get(p).unwrap().name.clone());
        assert_eq!(there.collect::<Vec<_>>(), picked);
        Some(names(&s).join(" "))
    };
    // Between two, from before and from after, and from another parent.
    let is = |paths: &[&[usize]], to: Option<&[usize]>, at: usize, want: &str| {
        assert_eq!(moved(paths, to, at).as_deref(), Some(want));
    };
    let a = Some(&[0][..]);
    is(&[&[0, 0]], a, 2, "a a/a1 a/a1/x a/a0 a/a2 b b/b0 c");
    is(&[&[0, 2]], a, 0, "a a/a2 a/a0 a/a1 a/a1/x b b/b0 c");
    is(&[&[2], &[0, 0]], a, 2, "a a/a1 a/a1/x a/a0 a/c a/a2 b b/b0");
    is(&[&[1, 0], &[0, 1, 0]], None, 1, "a a/a0 a/a1 a/a2 x b0 b c");
    is(&[&[1], &[2]], None, 0, "b b/b0 c a a/a0 a/a1 a/a1/x a/a2");
    is(&[&[0], &[2]], None, 99, "b b/b0 a a/a0 a/a1 a/a1/x a/a2 c");
    // Where they are is nowhere else.
    let same = names(&tree()).join(" ");
    is(&[&[0, 1]], a, 1, &same);
    is(&[&[0, 1]], a, 2, &same);
    // Under one after those that go: its path is another afterwards.
    is(
        &[&[0], &[1, 0]],
        Some(&[2]),
        0,
        "b c c/a c/a/a0 c/a/a1 c/a/a1/x c/a/a2 c/b0",
    );
    is(
        &[&[0, 0]],
        Some(&[0, 1]),
        9,
        "a a/a1 a/a1/x a/a1/a0 a/a2 b b/b0 c",
    );
    // Into itself, under itself, and nowhere.
    assert_eq!(moved(&[&[0]], Some(&[0]), 0), None);
    assert_eq!(moved(&[&[2], &[0]], Some(&[0, 1]), 0), None);
    assert_eq!(moved(&[&[0]], Some(&[7]), 0), None);
}

#[test]
fn copies_come_right_after_their_own() {
    let mut s = tree();
    let of = [vec![2], vec![0, 0], vec![0, 1], vec![0, 1, 0], vec![9]];
    let new = s.duplicate(&of, Refs::Scene, &lib(), |e| e.visible = false);
    let all = "a a/a0 a/a0-2 a/a1 a/a1/x a/a1-2 a/a1-2/x a/a2 b b/b0 c c-2";
    assert_eq!(names(&s).join(" "), all);
    assert_eq!(new, [vec![0, 1], vec![0, 3], vec![3]]);
    assert!(new.iter().all(|p| !s.get(p).unwrap().visible));

    // One in the list of another's parent.
    let mut s = tree();
    let new = s.duplicate(&[vec![0], vec![1, 0]], Refs::Scene, &lib(), |_| ());
    assert_eq!(new, [vec![1], vec![2, 1]]);
    assert_eq!(s.get(&[2, 1]).unwrap().name, "b0-2");
    assert!(s.duplicate(&[], Refs::Scene, &lib(), |_| ()).is_empty());
}

#[test]
fn what_is_taken_out_is_in_the_order_of_the_tree() {
    let mut s = tree();
    let paths = [
        vec![2],
        vec![0, 1],
        vec![0, 1, 0],
        vec![1, 0],
        vec![0, 0],
        vec![5],
    ];
    let out: Vec<String> = s.take(&paths).into_iter().map(|e| e.name).collect();
    assert_eq!(out, ["a0", "a1", "b0", "c"]);
    assert_eq!(names(&s).join(" "), "a a/a2 b");
}

/// A thousand copies of one entity, all with its name: quick, and none alike.
#[test]
fn many_copies_of_one_name() {
    let mut s = Scene::new("t");
    s.entities = vec![Entity::new("crate"), Entity::new("crate-3")];
    let clip = Clip {
        entities: vec![Entity::new("crate"); 5_000],
        from: vec!["crate".into(); 5_000],
    };
    clip.paste(&mut s, None, usize::MAX, Refs::Scene, &lib())
        .unwrap();
    let mut all = names(&s);
    assert_eq!(all[2..5], ["crate-2", "crate-4", "crate-5"]);
    all.sort();
    all.dedup();
    assert_eq!(all.len(), 5_002);
}
